//! Phase-residual ("grid drift") analysis.
//!
//! A per-window BPM argmax cannot resolve small tempo errors: folding 4 beats
//! of onsets tells you the tempo to within a few BPM at best. But the quantity
//! that actually matters for charting is not local BPM — it is whether one
//! grid stays glued to the music over the long run:
//!
//! ```text
//! t_n = offset + Σ 60 / BPM
//! ```
//!
//! So measure that directly. Against a reference grid `(bpm_ref, offset)`,
//! express every onset as a beat position and take its signed deviation from
//! the nearest subdivision. Bin those deviations in time and unwrap them, and
//! you get a curve `r(t)` in beats. A constant, correct grid gives a flat
//! curve. A tempo error makes it ramp: the reference grid counts beats at
//! `B_ref` while the music counts them at `B_actual`, so the residual falls
//! behind whenever the music is the faster of the two.
//!
//! ```text
//! dr/dt = (B_ref - B_actual) / 60      [beats per second]
//! ```
//!
//! That inverts to `B_actual = B_ref - 60 · dr/dt`. Fitting a slope over 10 s
//! with per-bin precision of ~0.02 beats resolves BPM to ~0.12 — an order of
//! magnitude past what window folding can see. Change points become slope
//! breaks, which is a plain piecewise-linear regression.

use crate::config::AnalyzerConfig;
use crate::types::Onset;

/// One time bin of the residual curve.
#[derive(Clone, Debug)]
pub struct DriftPoint {
    pub time: f64,
    /// Unwrapped deviation from the reference grid, in beats.
    pub beats: f64,
    /// Resultant vector length. Low means the bin had no coherent grid.
    pub weight: f64,
}

#[derive(Clone, Debug)]
pub struct DriftCurve {
    pub bpm_ref: f64,
    pub offset: f64,
    /// Subdivisions per beat the residual is measured against.
    pub subdivision: f64,
    pub points: Vec<DriftPoint>,
    /// Bins that held enough onsets to be measured at all.
    pub bins_measurable: usize,
}

impl DriftCurve {
    /// Fraction of the measurable bins that actually produced a point.
    ///
    /// A bin is dropped when its onsets have no coherent position against the
    /// reference grid — and that is not a neutral absence. The commonest cause
    /// is a tempo whose beats land *between* the subdivisions being measured: a
    /// 3/2 change puts them at thirds of a beat, and at `subdivision = 4` three
    /// onsets 120° apart in the folded angle sum to nothing. So the section is
    /// not merely unmeasured, it is measured to be off this grid — evidence
    /// against "one tempo", not evidence for it. Without this the curve reports
    /// a clean straight line over the half of the track it could still see.
    pub fn coverage(&self) -> f64 {
        if self.bins_measurable == 0 {
            return 0.0;
        }
        self.points.len() as f64 / self.bins_measurable as f64
    }
}

/// A straight run of the curve: constant tempo over `[start, end)`.
#[derive(Clone, Debug)]
pub struct DriftSegment {
    pub start: f64,
    pub end: f64,
    pub bpm: f64,
    /// beats per second of residual accumulation
    pub slope: f64,
    pub intercept: f64,
    pub weight: f64,
}

/// Build the residual curve of `onsets` against the grid `(bpm_ref, offset)`.
pub fn drift_curve(
    onsets: &[Onset],
    bpm_ref: f64,
    offset: f64,
    duration: f64,
    config: &AnalyzerConfig,
) -> DriftCurve {
    let q = config.drift_subdivision.max(1.0);
    let quantum = 1.0 / q;
    let bin = drift_bin_seconds(bpm_ref, duration, config);

    let mut points: Vec<DriftPoint> = Vec::new();
    let mut prev: Option<(f64, f64)> = None;
    let mut slope = 0.0f64;
    let mut have_slope = false;

    let mut bin_start = onsets.first().map(|o| o.time).unwrap_or(0.0);
    let mut idx = 0usize;
    let mut measurable = 0usize;
    while bin_start < duration {
        let bin_end = bin_start + bin;
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        let mut total = 0.0f64;
        let mut t_sum = 0.0f64;
        let mut n = 0usize;

        let mut j = idx;
        while j < onsets.len() && onsets[j].time < bin_end {
            let o = &onsets[j];
            if o.time >= bin_start {
                let x = (o.time - offset) * bpm_ref / 60.0;
                let ang = std::f64::consts::TAU * q * x;
                let w = f64::from(o.strength);
                re += w * ang.cos();
                im += w * ang.sin();
                total += w;
                t_sum += o.time * w;
                n += 1;
            }
            j += 1;
        }
        idx = j;

        let mag = (re * re + im * im).sqrt();
        if n >= config.drift_min_onsets_per_bin && total > 0.0 {
            measurable += 1;
        }
        if n >= config.drift_min_onsets_per_bin
            && total > 0.0
            && mag / total > config.drift_min_coherence
        {
            let time = t_sum / total;
            // arg(z) is the strength-weighted circular mean of the deviations.
            let raw = im.atan2(re) / (std::f64::consts::TAU * q);
            let predicted = match prev {
                Some((tp, vp)) => vp + slope * (time - tp),
                None => 0.0,
            };
            let k = ((predicted - raw) / quantum).round();
            let beats = raw + k * quantum;

            if let Some((tp, vp)) = prev {
                if time > tp + 1e-9 {
                    let s = (beats - vp) / (time - tp);
                    slope = if have_slope { 0.6 * slope + 0.4 * s } else { s };
                    have_slope = true;
                }
            }
            prev = Some((time, beats));
            points.push(DriftPoint {
                time,
                beats,
                weight: mag,
            });
        }

        bin_start = bin_end;
    }

    DriftCurve {
        bpm_ref,
        offset,
        subdivision: q,
        points,
        bins_measurable: measurable,
    }
}

fn drift_bin_seconds(bpm_ref: f64, duration: f64, config: &AnalyzerConfig) -> f64 {
    let bar = config.bar_seconds(bpm_ref);
    // Keep the DP below a few hundred points on long tracks.
    (bar * config.drift_bin_bars).max(duration / config.drift_max_points as f64)
}

/// Weighted-least-squares prefix sums, so any interval fit is O(1).
struct LineSums {
    s0: Vec<f64>,
    s1: Vec<f64>,
    s2: Vec<f64>,
    t0: Vec<f64>,
    t1: Vec<f64>,
    t2: Vec<f64>,
}

struct Line {
    slope: f64,
    intercept: f64,
    sse: f64,
    weight: f64,
}

impl LineSums {
    fn new(points: &[DriftPoint]) -> Self {
        let n = points.len();
        let mut s = LineSums {
            s0: vec![0.0; n + 1],
            s1: vec![0.0; n + 1],
            s2: vec![0.0; n + 1],
            t0: vec![0.0; n + 1],
            t1: vec![0.0; n + 1],
            t2: vec![0.0; n + 1],
        };
        for (i, p) in points.iter().enumerate() {
            let w = p.weight;
            let t = p.time;
            let v = p.beats;
            s.s0[i + 1] = s.s0[i] + w;
            s.s1[i + 1] = s.s1[i] + w * t;
            s.s2[i + 1] = s.s2[i] + w * t * t;
            s.t0[i + 1] = s.t0[i] + w * v;
            s.t1[i + 1] = s.t1[i] + w * v * t;
            s.t2[i + 1] = s.t2[i] + w * v * v;
        }
        s
    }

    /// Best line over points `[i, j)`.
    fn fit(&self, i: usize, j: usize) -> Line {
        let s0 = self.s0[j] - self.s0[i];
        let s1 = self.s1[j] - self.s1[i];
        let s2 = self.s2[j] - self.s2[i];
        let t0 = self.t0[j] - self.t0[i];
        let t1 = self.t1[j] - self.t1[i];
        let t2 = self.t2[j] - self.t2[i];
        if s0 <= 1e-12 {
            return Line {
                slope: 0.0,
                intercept: 0.0,
                sse: 0.0,
                weight: 0.0,
            };
        }
        let det = s0 * s2 - s1 * s1;
        if det.abs() < 1e-12 {
            let mean = t0 / s0;
            return Line {
                slope: 0.0,
                intercept: mean,
                sse: (t2 - 2.0 * mean * t0 + mean * mean * s0).max(0.0),
                weight: s0,
            };
        }
        let slope = (s0 * t1 - s1 * t0) / det;
        let intercept = (t0 - slope * s1) / s0;
        let sse = (t2 - intercept * t0 - slope * t1).max(0.0);
        Line {
            slope,
            intercept,
            sse,
            weight: s0,
        }
    }
}

/// Largest deviation from the best single straight line, in beats.
///
/// This is the constant-tempo test: a straight line means one BPM (the line's
/// slope only corrects `bpm_ref`), so what matters is how far the curve strays
/// from *any* straight line — not from horizontal.
pub fn max_line_residual(curve: &DriftCurve) -> Option<(f64, f64)> {
    if curve.points.len() < 4 {
        return None;
    }
    let sums = LineSums::new(&curve.points);
    let line = sums.fit(0, curve.points.len());
    let mut worst = 0.0f64;
    for p in &curve.points {
        let pred = line.intercept + line.slope * p.time;
        worst = worst.max((p.beats - pred).abs());
    }
    Some((worst, curve.bpm_ref - 60.0 * line.slope))
}

/// Noise floor of the curve, estimated from successive differences.
fn noise_variance(points: &[DriftPoint]) -> f64 {
    if points.len() < 3 {
        return 1e-6;
    }
    let mut diffs: Vec<f64> = points
        .windows(2)
        .map(|w| (w[1].beats - w[0].beats).abs())
        .collect();
    diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    // Median absolute successive difference; /sqrt(2) for the differencing,
    // /0.6745 to reach a sigma estimate. Median keeps real breaks out of it.
    let med = diffs[diffs.len() / 2];
    let sigma = med / (std::f64::consts::SQRT_2 * 0.6745);
    (sigma * sigma).max(1e-8)
}

/// Piecewise-linear fit of the curve: each run is a constant-tempo stretch.
pub fn segment_drift(curve: &DriftCurve, config: &AnalyzerConfig) -> Vec<DriftSegment> {
    let pts = &curve.points;
    let n = pts.len();
    if n < 6 {
        return Vec::new();
    }

    let sums = LineSums::new(pts);
    let sigma2 = noise_variance(pts);
    let total_weight = sums.s0[n].max(1e-12);
    // Penalty per breakpoint, scaled to the noise the curve actually carries.
    let penalty = config.drift_split_penalty * sigma2 * total_weight / n as f64;

    let min_dur = config.min_segment_beats * 60.0 / curve.bpm_ref.max(1.0);
    let min_pts = 3usize;

    let mut best = vec![f64::INFINITY; n + 1];
    let mut prev = vec![0usize; n + 1];
    best[0] = 0.0;
    for j in min_pts..=n {
        for i in 0..=j.saturating_sub(min_pts) {
            if best[i].is_infinite() {
                continue;
            }
            if pts[j - 1].time - pts[i].time < min_dur {
                continue;
            }
            let cost = best[i] + sums.fit(i, j).sse + if i == 0 { 0.0 } else { penalty };
            if cost < best[j] {
                best[j] = cost;
                prev[j] = i;
            }
        }
    }
    if best[n].is_infinite() {
        return Vec::new();
    }

    let mut bounds = vec![n];
    let mut j = n;
    while j > 0 {
        j = prev[j];
        bounds.push(j);
    }
    bounds.reverse();

    let mut out = Vec::new();
    let max_gap = 1.5 * config.bar_seconds(curve.bpm_ref);
    for w in bounds.windows(2) {
        let (i, j) = (w[0], w[1]);
        let pieces = split_range_at_gaps(pts, i, j, max_gap);
        let pieces = if pieces.is_empty() {
            vec![(i, j)]
        } else {
            pieces
        };
        for (a, b) in pieces {
            let line = sums.fit(a, b);
            out.push(DriftSegment {
                start: pts[a].time,
                end: pts[b - 1].time,
                bpm: curve.bpm_ref - 60.0 * line.slope,
                slope: line.slope,
                intercept: line.intercept,
                weight: line.weight,
            });
        }
    }
    out
}

/// A line fitted across a silence longer than a bar is not a tempo: it is two
/// measurements with a hole between them. Split those ranges so a short
/// excursion followed by a quiet bar does not get a run that lasts until the
/// next audible downbeat.
fn split_range_at_gaps(
    pts: &[DriftPoint],
    i: usize,
    j: usize,
    max_gap: f64,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut a = i;
    for k in i + 1..j {
        if pts[k].time - pts[k - 1].time > max_gap {
            if k - a >= 3 {
                out.push((a, k));
            }
            a = k;
        }
    }
    if j - a >= 3 {
        out.push((a, j));
    }
    out
}

/// One constant-tempo run of the curve, with the crossing times that bound it.
#[derive(Clone, Copy, Debug)]
pub struct DriftRun {
    pub start: f64,
    pub end: f64,
    pub bpm: f64,
}

/// Where two adjacent fitted lines meet — the tempo change itself.
fn crossing(a: &DriftSegment, b: &DriftSegment) -> f64 {
    if (a.slope - b.slope).abs() <= 1e-12 {
        return 0.5 * (a.end + b.start);
    }
    let cross = (b.intercept - a.intercept) / (a.slope - b.slope);
    if cross.is_finite() && cross > a.start && cross < b.end {
        cross
    } else {
        0.5 * (a.end + b.start)
    }
}

/// The curve's own answer to the whole question: constant-tempo runs and the
/// times they hand over.
///
/// Adjacent DP segments whose tempi differ by less than `drift_min_bpm_change`
/// are one run. The DP splits on the *shape* of the residual, and a break that
/// does not move the tempo is a bend in the noise, not a tempo change.
///
/// The BPM here is worth carrying rather than re-deriving: it comes from a
/// slope fitted over the whole run, so it resolves to ~0.1 BPM, where folding
/// the few seconds of onsets around a change point resolves a couple of BPM at
/// best — not enough to see a 150 → 152 step at all.
pub fn drift_runs(segments: &[DriftSegment], config: &AnalyzerConfig) -> Vec<DriftRun> {
    if segments.is_empty() {
        return Vec::new();
    }
    let mut runs = vec![DriftRun {
        start: segments[0].start,
        end: segments[0].end,
        bpm: segments[0].bpm,
    }];
    for w in segments.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let last = runs.last_mut().expect("seeded above");
        if (a.bpm - b.bpm).abs() < config.drift_min_bpm_change {
            // Same tempo either side: absorb, weighting by run length so the
            // longer stretch keeps its estimate.
            let wa = (last.end - last.start).max(1e-9);
            let wb = (b.end - b.start).max(1e-9);
            last.bpm = (last.bpm * wa + b.bpm * wb) / (wa + wb);
            last.end = b.end;
            continue;
        }
        let cross = crossing(a, b);
        last.end = cross;
        runs.push(DriftRun {
            start: cross,
            end: b.end,
            bpm: b.bpm,
        });
    }
    runs
}

/// Time ranges where the tempo changes, read off the slope breaks.
///
/// The returned interval brackets the true change point: the exact crossing is
/// where the two adjacent lines intersect, widened to the bin spacing so the
/// downstream bar/beat search has room.
pub fn drift_neighborhoods(
    segments: &[DriftSegment],
    config: &AnalyzerConfig,
    bpm_ref: f64,
) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let bar = config.bar_seconds(bpm_ref);
    for w in segments.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if (a.bpm - b.bpm).abs() < config.drift_min_bpm_change {
            continue;
        }
        let cross = crossing(a, b);
        out.push((cross - bar, cross + bar));
    }
    out
}

/// Convenience: is one grid enough for the whole track?
///
/// Returns the slope-corrected BPM when the answer is yes.
pub fn constant_by_drift(curve: &DriftCurve, config: &AnalyzerConfig) -> Option<f64> {
    if curve.coverage() < config.drift_min_coverage {
        return None;
    }
    let (worst, corrected) = max_line_residual(curve)?;
    (worst <= config.constant_max_drift_beats).then_some(corrected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Onset;

    fn grid(segments: &[(f64, f64)], duration: f64) -> Vec<Onset> {
        let mut out = Vec::new();
        for (i, &(start, bpm)) in segments.iter().enumerate() {
            let end = segments.get(i + 1).map(|(t, _)| *t).unwrap_or(duration);
            let period = 60.0 / bpm;
            let mut t = start;
            while t < end - 1e-9 && t < duration {
                out.push(Onset {
                    time: t,
                    strength: 1.0,
                });
                t += period;
            }
        }
        out
    }

    #[test]
    fn subdivision_agreement_cannot_override_drift_from_tempo_changes() {
        let config = AnalyzerConfig::default();
        let cases = [
            (
                180.0,
                120.0,
                grid(
                    &[
                        (0.0, 180.0),
                        (60.0, 180.0 * 10.0 / 9.5),
                        (60.0 + 9.5 / 3.0, 180.0),
                    ],
                    120.0,
                ),
            ),
            (150.0, 100.0, {
                let mut onsets = grid(&[(0.0, 150.0), (40.0, 170.0), (55.0, 150.0)], 100.0);
                for onset in onsets
                    .iter_mut()
                    .filter(|onset| (40.0..55.0).contains(&onset.time))
                {
                    onset.strength = 0.18;
                }
                onsets
            }),
            (
                150.0,
                80.0,
                grid(
                    &[
                        (0.0, 150.0),
                        (40.025, 150.0),
                        (40.85, 150.0),
                        (41.675, 150.0),
                        (42.4, 200.0),
                    ],
                    80.0,
                ),
            ),
        ];
        for (bpm, duration, onsets) in cases {
            let curve = drift_curve(&onsets, bpm, 0.0, duration, &config);
            assert_eq!(
                constant_by_drift(&curve, &config),
                None,
                "{bpm} BPM, {duration}s"
            );
            let analysis = crate::analyze_onsets(&onsets, duration, &config).unwrap();
            assert_eq!(
                analysis.mode,
                crate::TempoMode::Variable,
                "{bpm} BPM, {duration}s: {:?}",
                analysis.segments
            );
        }
    }

    #[test]
    fn constant_grid_is_flat() {
        let cfg = AnalyzerConfig::default();
        let onsets = grid(&[(0.1, 150.0)], 120.0);
        let curve = drift_curve(&onsets, 150.0, 0.1, 120.0, &cfg);
        let (worst, bpm) = max_line_residual(&curve).unwrap();
        assert!(worst < 0.01, "residual {worst}");
        assert!((bpm - 150.0).abs() < 0.05, "bpm {bpm}");
    }

    #[test]
    fn wrong_reference_bpm_shows_as_slope() {
        let cfg = AnalyzerConfig::default();
        let onsets = grid(&[(0.0, 152.0)], 120.0);
        // Reference is 2 BPM slow: the curve should ramp, and the slope should
        // recover the true tempo even though the line stays straight.
        let curve = drift_curve(&onsets, 150.0, 0.0, 120.0, &cfg);
        let (worst, bpm) = max_line_residual(&curve).unwrap();
        assert!(worst < 0.02, "residual {worst}");
        assert!((bpm - 152.0).abs() < 0.1, "recovered {bpm}");
    }

    #[test]
    fn small_step_breaks_the_line() {
        let cfg = AnalyzerConfig::default();
        let change = 60.0;
        let onsets = grid(&[(0.0, 150.0), (change, 152.0)], 120.0);
        let curve = drift_curve(&onsets, 150.0, 0.0, 120.0, &cfg);
        assert!(constant_by_drift(&curve, &cfg).is_none());

        let segs = segment_drift(&curve, &cfg);
        assert!(segs.len() >= 2, "segments {segs:?}");
        let hoods = drift_neighborhoods(&segs, &cfg, 150.0);
        assert!(
            hoods.iter().any(|(a, b)| *a <= change && *b >= change),
            "neighborhoods {hoods:?} miss {change}"
        );
    }

    #[test]
    fn runs_carry_the_tempi_a_local_fold_cannot_resolve() {
        let cfg = AnalyzerConfig::default();
        let change = 60.0;
        let onsets = grid(&[(0.0, 150.0), (change, 152.0)], 120.0);
        let curve = drift_curve(&onsets, 150.0, 0.0, 120.0, &cfg);
        let runs = drift_runs(&segment_drift(&curve, &cfg), &cfg);
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!((runs[0].bpm - 150.0).abs() < 0.2, "{runs:?}");
        assert!((runs[1].bpm - 152.0).abs() < 0.2, "{runs:?}");
        assert!((runs[1].start - change).abs() < 1.0, "{runs:?}");
    }

    #[test]
    fn a_tempo_off_the_subdivisions_drops_coverage() {
        let cfg = AnalyzerConfig::default();
        // 140 -> 210 is 3:2, so the second half's beats land on thirds of the
        // reference beat and cancel in the folded angle. Those bins are dropped,
        // and the curve must not then report the half it can still see as flat.
        let change = 40.0;
        let onsets = grid(&[(0.0, 140.0), (change, 210.0)], 80.0);
        let curve = drift_curve(&onsets, 140.0, 0.0, 80.0, &cfg);
        assert!(curve.coverage() < 0.75, "coverage {}", curve.coverage());
        assert!(constant_by_drift(&curve, &cfg).is_none());
    }

    #[test]
    fn a_quiet_gap_does_not_extend_the_run() {
        let cfg = AnalyzerConfig::default();
        let bump = 40.0;
        let bump_end = 55.0;
        let resume = 64.0;
        let mut onsets = grid(&[(0.0, 150.0), (bump, 152.0)], bump_end);
        onsets.extend(grid(&[(resume, 150.0)], 90.0));
        let curve = drift_curve(&onsets, 150.0, 0.0, 90.0, &cfg);
        let runs = drift_runs(&segment_drift(&curve, &cfg), &cfg);
        let bump_run = runs
            .iter()
            .find(|r| (r.bpm - 152.0).abs() < 0.8)
            .unwrap_or_else(|| panic!("no 152 run in {runs:?}"));
        assert!(
            bump_run.end < resume - 1.0,
            "152 run lasted until {} (resume {resume}) in {runs:?}",
            bump_run.end
        );
    }
}
