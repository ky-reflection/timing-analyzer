//! Synthetic accuracy benchmark for the variable-tempo path.
//!
//! Feeds onset sequences straight into `analyze_onsets` so the tempo logic is
//! measured without onset-detector noise on top. Cases carry jitter, dropouts,
//! syncopation and subdivisions so the numbers mean something.

use timing_analyzer::config::AnalyzerConfig;
use timing_analyzer::types::{Onset, TempoSegment};

/// Deterministic xorshift so runs are comparable.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Roughly gaussian via sum of uniforms.
    fn normal(&mut self) -> f64 {
        (0..6).map(|_| self.unit()).sum::<f64>() - 3.0
    }
}

#[derive(Clone)]
struct Case {
    name: &'static str,
    /// Ground truth `(start_time, bpm)`, first entry's start is the offset.
    truth: Vec<(f64, f64)>,
    duration: f64,
    /// Onset time jitter, seconds (1 sigma).
    jitter: f64,
    /// Probability a beat onset is missing.
    dropout: f64,
    /// Probability an 8th-note position also fires.
    eighths: f64,
    /// Probability a 16th-note position also fires.
    sixteenths: f64,
    /// Off-grid ghost onsets per second.
    ghosts: f64,
}

impl Case {
    fn clean(name: &'static str, truth: Vec<(f64, f64)>, duration: f64) -> Self {
        Case {
            name,
            truth,
            duration,
            jitter: 0.0,
            dropout: 0.0,
            eighths: 0.0,
            sixteenths: 0.0,
            ghosts: 0.0,
        }
    }

    /// Something closer to a real track: unreliable beats, subdivisions, noise.
    fn messy(mut self) -> Self {
        self.jitter = 0.008;
        self.dropout = 0.15;
        self.eighths = 0.55;
        self.sixteenths = 0.20;
        self.ghosts = 0.35;
        self
    }
}

/// True beat times, accumulated so long-run phase never drifts.
fn truth_beats(case: &Case) -> Vec<f64> {
    let mut beats = Vec::new();
    for (i, &(start, bpm)) in case.truth.iter().enumerate() {
        let end = case
            .truth
            .get(i + 1)
            .map(|(t, _)| *t)
            .unwrap_or(case.duration);
        let period = 60.0 / bpm;
        let mut t = start;
        while t < end - 1e-9 && t < case.duration {
            beats.push(t);
            t += period;
        }
    }
    beats
}

fn generate(case: &Case, seed: u64) -> Vec<Onset> {
    let mut rng = Rng(seed | 1);
    let mut onsets: Vec<Onset> = Vec::new();

    for (i, &(start, bpm)) in case.truth.iter().enumerate() {
        let end = case
            .truth
            .get(i + 1)
            .map(|(t, _)| *t)
            .unwrap_or(case.duration);
        let period = 60.0 / bpm;
        let mut t = start;
        while t < end - 1e-9 && t < case.duration {
            if rng.unit() >= case.dropout {
                onsets.push(Onset {
                    time: t + rng.normal() * case.jitter,
                    strength: 0.75 + 0.25 * rng.unit() as f32,
                });
            }
            if rng.unit() < case.eighths {
                onsets.push(Onset {
                    time: t + period * 0.5 + rng.normal() * case.jitter,
                    strength: 0.35 + 0.25 * rng.unit() as f32,
                });
            }
            for k in [1.0, 3.0] {
                if rng.unit() < case.sixteenths {
                    onsets.push(Onset {
                        time: t + period * 0.25 * k + rng.normal() * case.jitter,
                        strength: 0.2 + 0.2 * rng.unit() as f32,
                    });
                }
            }
            t += period;
        }
    }

    let n_ghost = (case.ghosts * case.duration) as usize;
    for _ in 0..n_ghost {
        onsets.push(Onset {
            time: rng.unit() * case.duration,
            strength: 0.15 + 0.2 * rng.unit() as f32,
        });
    }

    onsets.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());
    onsets
}

/// Fraction of true beats with a detected beat within `tol`.
fn beat_recall(truth: &[f64], got: &[f64], tol: f64) -> f64 {
    if truth.is_empty() {
        return 0.0;
    }
    if got.is_empty() {
        return 0.0;
    }
    let mut hit = 0usize;
    let mut j = 0usize;
    for &t in truth {
        while j + 1 < got.len() && got[j + 1] < t {
            j += 1;
        }
        let mut best = f64::INFINITY;
        for k in j.saturating_sub(1)..(j + 2).min(got.len()) {
            best = best.min((got[k] - t).abs());
        }
        if best <= tol {
            hit += 1;
        }
    }
    hit as f64 / truth.len() as f64
}

/// BPM the detected map claims at time `t`.
fn bpm_at(segments: &[TempoSegment], t: f64) -> f64 {
    let mut bpm = segments.first().map(|s| s.bpm).unwrap_or(0.0);
    for seg in segments {
        if seg.start_time <= t + 1e-9 {
            bpm = seg.bpm;
        }
    }
    bpm
}

struct Report {
    name: String,
    mode: String,
    n_true: usize,
    n_got: usize,
    recall: f64,
    worst_bpm_err: f64,
    worst_cp_err: f64,
    ok: bool,
}

fn run_case(case: &Case, seed: u64, config: &AnalyzerConfig) -> Report {
    let onsets = generate(case, seed);
    let truth = truth_beats(case);
    let analysis = timing_analyzer::analyze_onsets(&onsets, case.duration, config);

    let Ok(analysis) = analysis else {
        return Report {
            name: case.name.to_string(),
            mode: "ERROR".into(),
            n_true: case.truth.len(),
            n_got: 0,
            recall: 0.0,
            worst_bpm_err: f64::INFINITY,
            worst_cp_err: f64::INFINITY,
            ok: false,
        };
    };

    let got: Vec<_> = analysis.beats.iter().map(|b| b.time).collect();
    let recall = beat_recall(&truth, &got, 0.025);

    // BPM sampled at the middle of every true segment.
    let mut worst_bpm_err: f64 = 0.0;
    for (i, &(start, bpm)) in case.truth.iter().enumerate() {
        let end = case
            .truth
            .get(i + 1)
            .map(|(t, _)| *t)
            .unwrap_or(case.duration);
        let mid = 0.5 * (start + end);
        worst_bpm_err = worst_bpm_err.max((bpm_at(&analysis.segments, mid) - bpm).abs());
    }

    // Change-point localisation: nearest detected boundary to each true one.
    let mut worst_cp_err: f64 = 0.0;
    for &(start, _) in case.truth.iter().skip(1) {
        let nearest = analysis
            .segments
            .iter()
            .skip(1)
            .map(|s| (s.start_time - start).abs())
            .fold(f64::INFINITY, f64::min);
        worst_cp_err = worst_cp_err.max(nearest);
    }

    if std::env::var("BENCH_DUMP").map(|v| case.name.contains(&v)) == Ok(true) {
        eprintln!("--- {}", case.name);
        eprintln!("  truth {:?}", case.truth);
        for s in &analysis.segments {
            eprintln!("  seg  start {:.4}  bpm {:.4}", s.start_time, s.bpm);
        }
    }

    let ok = analysis.segments.len() == case.truth.len()
        && worst_bpm_err < 1.0
        && worst_cp_err < 0.35
        && recall > 0.95;

    Report {
        name: case.name.to_string(),
        mode: format!("{:?}", analysis.mode),
        n_true: case.truth.len(),
        n_got: analysis.segments.len(),
        recall,
        worst_bpm_err,
        worst_cp_err,
        ok,
    }
}

fn bar(offset: f64, bpm: f64, bars: f64) -> f64 {
    offset + bars * 4.0 * 60.0 / bpm
}

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let off = 0.137;

    // 1. constant — must not be split
    out.push(Case::clean("constant-180", vec![(off, 180.0)], 120.0));

    // 2. single big step, on a bar line
    let c = bar(off, 180.0, 24.0);
    out.push(Case::clean(
        "step-180-200",
        vec![(off, 180.0), (c, 200.0)],
        c + 24.0 * 4.0 * 60.0 / 200.0,
    ));

    // 3. small step — the case per-window argmax cannot see
    let c = bar(off, 150.0, 24.0);
    out.push(Case::clean(
        "step-150-152",
        vec![(off, 150.0), (c, 152.0)],
        c + 24.0 * 4.0 * 60.0 / 152.0,
    ));

    // 4. halftime / double-time
    let c = bar(off, 174.0, 16.0);
    out.push(Case::clean(
        "step-174-87",
        vec![(off, 174.0), (c, 87.0)],
        c + 16.0 * 4.0 * 60.0 / 87.0,
    ));

    // 5. 3/2 ratio — fold_related_bpm hides this today
    let c = bar(off, 140.0, 16.0);
    out.push(Case::clean(
        "step-140-210",
        vec![(off, 140.0), (c, 210.0)],
        c + 16.0 * 4.0 * 60.0 / 210.0,
    ));

    // 6. short excursion that returns
    let c1 = bar(off, 190.0, 16.0);
    let c2 = c1 + 8.0 * 4.0 * 60.0 / 200.0;
    out.push(Case::clean(
        "excursion-190-200-190",
        vec![(off, 190.0), (c1, 200.0), (c2, 190.0)],
        c2 + 16.0 * 4.0 * 60.0 / 190.0,
    ));

    // 7. staircase
    let c1 = bar(off, 160.0, 12.0);
    let c2 = c1 + 12.0 * 4.0 * 60.0 / 170.0;
    let c3 = c2 + 12.0 * 4.0 * 60.0 / 180.0;
    out.push(Case::clean(
        "staircase-160-170-180-190",
        vec![(off, 160.0), (c1, 170.0), (c2, 180.0), (c3, 190.0)],
        c3 + 12.0 * 4.0 * 60.0 / 190.0,
    ));

    // 8. change late in a long track — <25% of windows differ
    let c = bar(off, 128.0, 60.0);
    out.push(Case::clean(
        "late-change-128-132",
        vec![(off, 128.0), (c, 132.0)],
        c + 12.0 * 4.0 * 60.0 / 132.0,
    ));

    // 9. change off the bar line (mid-bar)
    let c = bar(off, 175.0, 20.0) + 2.0 * 60.0 / 175.0;
    out.push(Case::clean(
        "offbar-175-186",
        vec![(off, 175.0), (c, 186.0)],
        c + 20.0 * 4.0 * 60.0 / 186.0,
    ));

    // 10. fractional BPMs, no integer snap to rescue us
    let c = bar(off, 145.5, 20.0);
    out.push(Case::clean(
        "fractional-145.5-151.25",
        vec![(off, 145.5), (c, 151.25)],
        c + 20.0 * 4.0 * 60.0 / 151.25,
    ));

    let clean: Vec<Case> = out.clone();
    for case in clean {
        let name: &'static str = Box::leak(format!("{}+messy", case.name).into_boxed_str());
        let mut messy = case.messy();
        messy.name = name;
        out.push(messy);
    }
    out
}

fn main() {
    let config = AnalyzerConfig::default();
    let seeds: Vec<u64> = std::env::args()
        .nth(1)
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| {
            (0..n)
                .map(|i| 0x9E3779B97F4A7C15u64.wrapping_mul(i + 1))
                .collect()
        })
        .unwrap_or_else(|| vec![0x9E3779B97F4A7C15]);

    // `BENCH_SEED=k` runs seed index k alone, so a failure found in a multi-seed
    // sweep can be reproduced and traced in one pass.
    let seeds = match std::env::var("BENCH_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        Some(k) => vec![0x9E3779B97F4A7C15u64.wrapping_mul(k + 1u64)],
        None => seeds,
    };

    let only = std::env::var("BENCH_ONLY").ok();
    let mut reports = Vec::new();
    for case in cases() {
        if let Some(f) = &only {
            if case.name != f {
                continue;
            }
        }
        for &seed in &seeds {
            reports.push(run_case(&case, seed, &config));
        }
    }

    println!(
        "{:<34} {:>9} {:>5} {:>5} {:>7} {:>9} {:>8}  {}",
        "case", "mode", "true", "got", "recall", "bpm_err", "cp_err", "ok"
    );
    for r in &reports {
        println!(
            "{:<34} {:>9} {:>5} {:>5} {:>7.3} {:>9.3} {:>8.3}  {}",
            r.name,
            r.mode,
            r.n_true,
            r.n_got,
            r.recall,
            r.worst_bpm_err,
            r.worst_cp_err,
            if r.ok { "ok" } else { "FAIL" }
        );
    }

    let pass = reports.iter().filter(|r| r.ok).count();
    let mean_recall = reports.iter().map(|r| r.recall).sum::<f64>() / reports.len() as f64;
    println!(
        "\npassed {}/{}   mean beat recall {:.3}",
        pass,
        reports.len(),
        mean_recall
    );
}
