use crate::config::AnalyzerConfig;
use crate::grid::{estimate_confidence, grid_error, grid_score, snap_to_beat};
use crate::tempo::{
    beat_only_score, fit_interval_tempo, fit_interval_tempo_coarse, octave_or_near,
    score_bpm_local, score_window_tempo,
};
use crate::types::{Onset, TempoCandidate, TempoSegment, TempoState, TempoWindow};
use std::collections::HashMap;

mod acceleration;
mod patterns;
pub(crate) use patterns::refine_patterns;
mod microsteps;
mod short_segments;
pub(crate) use acceleration::refine_acceleration;
pub(crate) use microsteps::recover_microsteps;
pub(crate) use short_segments::refine_short_segments;

const CHANGE_SEARCH_BARS: f64 = 3.0;
const SUPPORT_GAP_BARS: f64 = 1.5;

pub fn onsets_in_range(onsets: &[Onset], start: f64, end: f64) -> &[Onset] {
    let i = onsets.partition_point(|o| o.time < start);
    let j = i + onsets[i..].partition_point(|o| o.time < end);
    &onsets[i..j]
}

pub fn sliding_windows(
    onsets: &[Onset],
    duration: f64,
    window_sec: f64,
    hop_sec: f64,
    config: &AnalyzerConfig,
    fallback: Option<&crate::types::TempoCandidate>,
) -> Vec<TempoWindow> {
    let window_sec = window_sec.max(0.4);
    let hop_sec = hop_sec.max(0.2);
    let mut windows = Vec::new();
    let mut start = 0.0;
    while start < duration - window_sec * 0.35 {
        let end = (start + window_sec).min(duration);
        if end - start < window_sec * 0.45 && start > 0.0 {
            break;
        }
        let local = onsets_in_range(onsets, start, end);
        let mut candidates = score_window_tempo(local, config, config.local_candidates);
        if let Some(fb) = fallback {
            ensure_bpm_candidate(&mut candidates, local, fb.bpm, config);
        }
        if candidates.is_empty() {
            if let Some(fb) = fallback {
                candidates.push(crate::types::TempoCandidate {
                    bpm: fb.bpm,
                    phase: fb.phase,
                    score: 1e-3,
                });
            }
        }
        windows.push(TempoWindow {
            start,
            end,
            center: 0.5 * (start + end),
            candidates,
        });
        start += hop_sec;
    }
    windows
}

fn ensure_bpm_candidate(
    candidates: &mut Vec<crate::types::TempoCandidate>,
    onsets: &[Onset],
    bpm: f64,
    config: &AnalyzerConfig,
) {
    if candidates
        .iter()
        .any(|c| (c.bpm - bpm).abs() < config.merge_bpm_threshold)
    {
        return;
    }
    if onsets.len() < 4 {
        return;
    }
    candidates.push(score_bpm_local(onsets, bpm, config.half_beat_weight));
}

pub fn is_constant_tempo(windows: &[TempoWindow], global_bpm: f64, threshold: f64) -> bool {
    let bpms: Vec<f64> = windows
        .iter()
        .filter_map(|w| {
            w.candidates
                .first()
                .map(|c| fold_related_bpm(c.bpm, global_bpm))
        })
        .collect();
    if bpms.len() < 3 {
        return true;
    }
    let n = bpms.len() as f64;
    let tol = threshold.max(3.0);
    let close = bpms
        .iter()
        .filter(|b| (*b - global_bpm).abs() <= tol)
        .count();
    close as f64 >= 0.75 * n
}

fn fold_related_bpm(bpm: f64, global: f64) -> f64 {
    if bpm <= 0.0 || global <= 0.0 {
        return bpm;
    }
    let ratios = [
        1.0,
        2.0,
        0.5,
        4.0,
        0.25,
        1.5,
        2.0 / 3.0,
        3.0 / 2.0,
        4.0 / 3.0,
        3.0 / 4.0,
    ];
    let mut best = bpm;
    let mut best_d = (bpm - global).abs();
    for r in ratios {
        for c in [bpm * r, bpm / r] {
            let d = (c - global).abs();
            if d < best_d {
                best_d = d;
                best = c;
            }
        }
    }
    best
}

fn fold_octave_bpm(bpm: f64, global: f64) -> f64 {
    if bpm <= 0.0 || global <= 0.0 {
        return bpm;
    }
    let mut best = bpm;
    let mut best_d = (bpm - global).abs();
    for k in [-2i32, -1, 1, 2] {
        let c = bpm * 2f64.powi(k);
        let d = (c - global).abs();
        if d < best_d {
            best_d = d;
            best = c;
        }
    }
    best
}

fn monitor_hop(windows: &[TempoWindow], ref_bpm: f64, config: &AnalyzerConfig) -> f64 {
    if windows.len() >= 2 {
        (windows[1].start - windows[0].start).max(1e-3)
    } else {
        config.bar_seconds(ref_bpm.max(1.0))
    }
}

/// Sliding-window BPM as a change monitor: time ranges where local tempo
/// diverges from `ref_bpm` or jumps between adjacent windows.
pub fn monitor_neighborhoods(
    windows: &[TempoWindow],
    ref_bpm: f64,
    t0: f64,
    t1: f64,
    config: &AnalyzerConfig,
) -> Vec<(f64, f64)> {
    let alerts = monitor_alert_windows(windows, ref_bpm, t0, t1, config);
    merge_intervals(alerts, monitor_hop(windows, ref_bpm, config))
}

/// Unmerged 1-bar alerts. Folding a merged 40 s blob returns the parent BPM
/// and the insertion is dropped; each window is already one bar, which is the
/// minimum charting unit, so keep them as separate mid-tempo seeds.
pub fn monitor_alert_windows(
    windows: &[TempoWindow],
    ref_bpm: f64,
    t0: f64,
    t1: f64,
    config: &AnalyzerConfig,
) -> Vec<(f64, f64)> {
    let delta = config.monitor_bpm_delta;
    let mut alerts: Vec<(f64, f64)> = Vec::new();
    let mut prev_top: Option<f64> = None;
    for window in windows {
        if window.center < t0 || window.center > t1 {
            prev_top = window.candidates.first().map(|c| c.bpm);
            continue;
        }
        let Some(top) = window.candidates.first().map(|c| c.bpm) else {
            continue;
        };
        let folded = fold_octave_bpm(top, ref_bpm);
        let vs_ref = (folded - ref_bpm).abs() > delta;
        let vs_prev = prev_top.map(|p| (top - p).abs() > delta).unwrap_or(false);
        if vs_ref || vs_prev {
            let a = window.start.max(t0);
            let b = window.end.min(t1);
            if b > a {
                alerts.push((a, b));
            }
        }
        prev_top = Some(top);
    }
    alerts
}

fn merge_intervals(mut intervals: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    if intervals.is_empty() {
        return intervals;
    }
    intervals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    let mut cur = intervals[0];
    for &(a, b) in intervals.iter().skip(1) {
        if a <= cur.1 + gap {
            cur.1 = cur.1.max(b);
        } else {
            out.push(cur);
            cur = (a, b);
        }
    }
    out.push(cur);
    out
}

struct SplitCand {
    c: f64,
    b1: f64,
    b2: f64,
    score: f64,
}

struct IntervalIns {
    c1: f64,
    c2: f64,
    b_left: f64,
    b_mid: f64,
    b_right: f64,
    score: f64,
    /// How much better `b_mid` fits `[c1, c2)` than the parent, relative.
    local_gain: f64,
}

/// Change neighborhoods and constant-tempo runs extracted from the phase-residual curve.
#[derive(Clone, Copy, Debug)]
pub struct DriftHints<'a> {
    pub neighborhoods: &'a [(f64, f64)],
    pub runs: &'a [(f64, f64)],
}

struct MonitorSearch<'a> {
    onsets: &'a [Onset],
    windows: &'a [TempoWindow],
    drift: DriftHints<'a>,
    coarse: CoarseFits<'a>,
}

/// Build a piecewise-constant map: windows only locate change neighborhoods;
/// BPM and boundaries come from the current bar grid, then the left beat grid.
pub fn map_from_monitor(
    onsets: &[Onset],
    duration: f64,
    offset: f64,
    global_bpm: f64,
    windows: &[TempoWindow],
    drift: DriftHints<'_>,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    let t0 = offset.max(0.0).min(duration);
    let mut search = MonitorSearch {
        onsets,
        windows,
        drift,
        coarse: CoarseFits {
            config,
            intervals: HashMap::new(),
        },
    };
    let segments = search.split_recursive(t0, duration, global_bpm, 0);
    let segments = merge_short_segments(segments, duration, config);
    collapse_similar_segments(segments, config)
}

/// All intervals in one monitor search are slices of the same onset array
/// and use the same configuration. Different cut times can select the same
/// slice, so reuse the fit for those trials.
struct CoarseFits<'a> {
    config: &'a AnalyzerConfig,
    intervals: HashMap<(*const Onset, usize), Option<TempoCandidate>>,
}

impl CoarseFits<'_> {
    fn fit(&mut self, onsets: &[Onset]) -> Option<TempoCandidate> {
        if onsets.len() < 4 {
            return None;
        }
        self.intervals
            .entry((onsets.as_ptr(), onsets.len()))
            .or_insert_with(|| fit_interval_tempo_coarse(onsets, self.config))
            .clone()
    }
}

/// Re-read the residual against a segment's own BPM, but only when that BPM
/// is not the grid the global curve already used, and the segment is long
/// enough for a second curve to mean something.
///
/// A 210 section looks like ~200 against a 190 reference, so the 5 BPM steps
/// sitting on it are invisible — the same slope-break question the curve
/// answers for 150 → 152, asked of the grid that is actually playing. Short
/// excursions (a couple of bars) do not have enough bins; those stay with
/// the window monitor.
pub fn peel_by_local_drift(
    onsets: &[Onset],
    segments: &[TempoSegment],
    duration: f64,
    global_bpm: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < segments.len() {
        let seg = &segments[i];
        let start = seg.start_time;
        let end_i = segments
            .get(i + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let bars = (end_i - start) / config.bar_seconds(seg.bpm);
        if bars + 1e-6 < config.stability_window_bars
            || bpm_close(seg.bpm, global_bpm, config.drift_hint_tolerance)
        {
            out.push(seg.clone());
            i += 1;
            continue;
        }
        let alias = local_alias_bpm(seg.bpm, config);
        let mut last = i;
        while last + 1 < segments.len() {
            let nxt = &segments[last + 1];
            if bpm_close(nxt.bpm, global_bpm, config.drift_hint_tolerance)
                || (nxt.bpm - seg.bpm).abs() >= 0.5 * alias
            {
                break;
            }
            last += 1;
        }
        let end = segments
            .get(last + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let local = onsets_in_range(onsets, start, end);
        if local.len() < 8 {
            out.push(seg.clone());
            i += 1;
            continue;
        }
        let curve = crate::drift::drift_curve(local, seg.bpm, start, end, config);
        if curve.points.len() < 6 {
            out.push(seg.clone());
            i += 1;
            continue;
        }
        let runs = crate::drift::drift_runs(&crate::drift::segment_drift(&curve, config), config);
        let pieces = pieces_from_local_runs(&runs, start, end, seg.bpm, config);
        let valid = pieces.len() > 1
            && pieces.iter().enumerate().all(|(j, &(t, bpm))| {
                if !(config.bpm_min..=config.bpm_max).contains(&bpm) {
                    return false;
                }
                let t_next = pieces.get(j + 1).map(|p| p.0).unwrap_or(end);
                let mid = onsets_in_range(onsets, t, t_next);
                let d = (bpm - seg.bpm).abs();
                bpm_close(bpm, seg.bpm, config.merge_bpm_threshold)
                    || (!related_pulse(bpm, seg.bpm)
                        && mid.len() >= 8
                        && d > config.merge_bpm_threshold
                        && d < 0.5 * alias
                        && {
                            let s_old = grid_score_free_phase(mid, seg.bpm, t, config).max(1e-9);
                            let s_new = grid_score_free_phase(mid, bpm, t, config);
                            (s_new - s_old) / s_old >= config.split_rel_gain
                        })
            });
        if valid && preserves_local_boundaries(onsets, &segments[i..=last], &pieces, end, config) {
            out.extend(pieces.into_iter().map(|(start_time, bpm)| TempoSegment {
                start_time,
                bpm,
                confidence: seg.confidence,
            }));
        } else {
            // Commit a replacement only when every piece is supported.
            out.extend_from_slice(&segments[i..=last]);
        }
        i = last + 1;
    }
    collapse_similar_segments(out, config)
}

fn preserves_local_boundaries(
    onsets: &[Onset],
    original: &[TempoSegment],
    pieces: &[(f64, f64)],
    end: f64,
    config: &AnalyzerConfig,
) -> bool {
    original.iter().enumerate().all(|(i, seg)| {
        let start = seg.start_time;
        let stop = original.get(i + 1).map_or(end, |next| next.start_time);
        let count = pieces.partition_point(|p| p.0 <= start);
        if count == 0 || pieces.get(count).is_some_and(|p| p.0 < stop) {
            return true;
        }
        let replacement = pieces[count - 1].1;
        if bpm_close(replacement, seg.bpm, config.merge_bpm_threshold) {
            return true;
        }
        // The new fit covers a whole former segment. Check the onsets in
        // that segment independently, including segments near the group edge.
        let local = onsets_in_range(onsets, start, stop);
        local.len() >= 4
            && grid_score_free_phase(local, replacement, start, config)
                > (1.0 + config.split_rel_gain)
                    * grid_score_free_phase(local, seg.bpm, start, config)
    })
}

fn pieces_from_local_runs(
    runs: &[crate::drift::DriftRun],
    t0: f64,
    t1: f64,
    parent_bpm: f64,
    config: &AnalyzerConfig,
) -> Vec<(f64, f64)> {
    if runs.is_empty() {
        return vec![(t0, parent_bpm)];
    }
    let mut raw: Vec<(f64, f64, f64)> = Vec::new();
    for r in runs {
        let a = r.start.max(t0);
        let b = r.end.min(t1);
        if b > a + 1e-6 {
            raw.push((a, b, r.bpm));
        }
    }
    if raw.is_empty() {
        return vec![(t0, parent_bpm)];
    }
    raw[0].0 = t0;
    if let Some(last) = raw.last_mut() {
        last.1 = t1;
    }
    let mut merged: Vec<(f64, f64, f64)> = vec![raw[0]];
    for &(a, b, bpm) in raw.iter().skip(1) {
        let last = merged.last_mut().expect("seeded");
        if bpm_close(last.2, bpm, config.merge_bpm_threshold) {
            let wa = (last.1 - last.0).max(1e-9);
            let wb = (b - a).max(1e-9);
            last.2 = (last.2 * wa + bpm * wb) / (wa + wb);
            last.1 = b;
        } else {
            merged.push((a, b, bpm));
        }
    }
    let mut i = 0;
    while i < merged.len() {
        let (start, stop, bpm) = merged[i];
        if (stop - start) * bpm / 60.0 + 1e-6 >= config.min_segment_beats || merged.len() == 1 {
            i += 1;
            continue;
        }
        if i == 0 {
            merged[1].0 = merged[0].0;
            merged.remove(0);
        } else {
            merged[i - 1].1 = merged[i].1;
            merged.remove(i);
            i -= 1;
        }
    }
    merged.into_iter().map(|(a, _, bpm)| (a, bpm)).collect()
}

fn local_alias_bpm(bpm_ref: f64, config: &AnalyzerConfig) -> f64 {
    let bin = config.drift_bin_bars * config.bar_seconds(bpm_ref).max(1e-6);
    60.0 / (config.drift_subdivision.max(1.0) * bin)
}

/// BPM the residual curve claims at time `t`, if it claims one.
///
/// `runs` is `(start_time, bpm)`, sorted. This is the curve's answer to "what
/// tempo is playing here" — worth consulting because it comes from a slope
/// fitted over a whole run, good to ~0.1 BPM, where folding the few seconds of
/// onsets around a candidate boundary is good to a couple of BPM at best.
fn run_bpm_at(runs: &[(f64, f64)], t: f64) -> Option<f64> {
    let mut out = None;
    for &(start, bpm) in runs {
        if start <= t + 1e-9 {
            out = Some(bpm);
        } else {
            break;
        }
    }
    out
}

/// Grid score of `onsets` at `bpm`, with the phase fitted rather than pinned.
///
/// Pinning a grid's phase to the boundary it starts at is right where the
/// boundary is the anchor — that is the physics, and the constraint is what
/// localises the change. It stops being right on the far side of an excursion.
/// There the term scores the parent tempo *resuming*, and where its beats fall
/// is set by the whole history: the boundary, plus however many beats the
/// middle section ran. The middle tempo is known only to folding precision,
/// about 2 BPM, and that error accumulates over the excursion's full length —
/// several bars at 200 BPM already displaces the resumed grid by more than a
/// beat. Pinning there asserts a phase nobody measured.
///
/// The failure is not a near miss. `grid_score` folds modulo the period, so
/// pinning turns the objective into a comb with the incoming *beat* period
/// while the candidates step along the outgoing *bar* grid. The two are
/// incommensurate, so the winner is whichever candidate lands near a beat
/// rather than the one nearest the change — an error of a whole bar, decided
/// at the coarse stage that fixes which bar the refinement may work inside.
fn grid_score_free_phase(
    onsets: &[Onset],
    bpm: f64,
    fallback: f64,
    config: &AnalyzerConfig,
) -> f64 {
    if onsets.len() < 4 {
        return grid_score(onsets, bpm, fallback);
    }
    let phase = score_bpm_local(onsets, bpm, config.half_beat_weight).phase;
    grid_score(onsets, bpm, phase)
}

fn blend_hint(fit: f64, hint: Option<f64>, config: &AnalyzerConfig) -> f64 {
    match hint {
        Some(h) if (h - fit).abs() <= config.drift_hint_tolerance => h,
        _ => fit,
    }
}

impl MonitorSearch<'_> {
    fn split_recursive(
        &mut self,
        t0: f64,
        t1: f64,
        parent_bpm: f64,
        depth: usize,
    ) -> Vec<TempoSegment> {
        const MAX_DEPTH: usize = 16;
        let onsets = self.onsets;
        let config = self.coarse.config;
        let bpm = parent_bpm.max(1.0);
        let beats = (t1 - t0) * bpm / 60.0;
        if depth >= MAX_DEPTH || beats + 1e-6 < 2.0 * config.min_segment_beats {
            return vec![leaf_segment(onsets, t0, t1, parent_bpm, config)];
        }

        // Residual-curve breaks, clipped to this interval. Merged with zero gap so
        // two nearby changes stay two candidates, not one blur.
        let mut curve_nh: Vec<(f64, f64)> = Vec::new();
        for &(a, b) in self.drift.neighborhoods {
            let (a, b) = (a.max(t0), b.min(t1));
            if b > a {
                curve_nh.push((a, b));
            }
        }
        curve_nh = merge_intervals(curve_nh, 0.0);

        let alert_windows = monitor_alert_windows(self.windows, parent_bpm, t0, t1, config);
        let mut monitor_nh = merge_intervals(
            alert_windows.clone(),
            monitor_hop(self.windows, parent_bpm, config),
        );
        if curve_nh.is_empty() && monitor_nh.is_empty() && depth == 0 {
            monitor_nh.push((t0, t1));
        }
        if curve_nh.is_empty() && monitor_nh.is_empty() {
            return vec![leaf_segment(onsets, t0, t1, parent_bpm, config)];
        }
        // Union is the search space for the *second* boundary of an insertion.
        let neighborhoods = merge_intervals([curve_nh.clone(), monitor_nh.clone()].concat(), 0.0);

        // Merging is right for "where might a change be" and wrong for "what tempo
        // plays in the middle": a merged span that covers *two* changes has no
        // single mid tempo, and folding it returns the majority BPM — which then
        // looks the same as the parent and the insertion is dropped. The curve's
        // own hoods are narrow enough to sit inside one run, so keep them as
        // separate hypotheses alongside the merged ones.
        let mut seeds: Vec<(f64, f64)> = neighborhoods.clone();
        for &nh in curve_nh
            .iter()
            .chain(monitor_nh.iter())
            .chain(alert_windows.iter())
        {
            if !seeds
                .iter()
                .any(|s| (s.0 - nh.0).abs() < 1e-9 && (s.1 - nh.1).abs() < 1e-9)
            {
                seeds.push(nh);
            }
        }
        let run_edge = config.min_segment_beats * 60.0 / parent_bpm.max(1.0);
        for (i, &(start, bpm)) in self.drift.runs.iter().enumerate() {
            if bpm_close(bpm, parent_bpm, config.merge_bpm_threshold) {
                continue;
            }
            let end = self
                .drift
                .runs
                .get(i + 1)
                .map(|(t, _)| *t)
                .unwrap_or(t1)
                .min(t1);
            let a = start.max(t0);
            let b = end.min(t1);
            if b - a >= run_edge {
                seeds.push((a, b));
            }
        }

        let all = onsets_in_range(onsets, t0, t1);
        // Null is "this interval is the parent tempo", not "whatever single BPM
        // folds out of the whole span". A later change inside the span would make
        // that fold a different tempo, and then a short insert is judged against
        // a hypothesis nobody is proposing.
        let s_one = grid_score(all, parent_bpm, t0).max(1e-9);

        let mut best: Option<IntervalIns> = None;
        for &nhood in &seeds {
            if let Some(ins) =
                self.insert_from_neighborhood(t0, t1, parent_bpm, nhood, &neighborhoods)
            {
                if accept_interval_gain(&ins, parent_bpm, s_one, config)
                    && best.as_ref().map(|b| ins.score > b.score).unwrap_or(true)
                {
                    best = Some(ins);
                }
            }
        }
        if best.is_none() {
            if let Some(split) =
                best_split(onsets, t0, t1, parent_bpm, &neighborhoods, &mut self.coarse)
            {
                best = Some(IntervalIns {
                    c1: split.c,
                    c2: t1,
                    b_left: split.b1,
                    b_mid: split.b2,
                    b_right: split.b2,
                    score: split.score,
                    local_gain: 1.0,
                });
            }
        }

        let Some(ins) = best else {
            return vec![leaf_segment(onsets, t0, t1, parent_bpm, config)];
        };

        let edge = config.min_segment_beats * 60.0 / ins.b_mid.max(1.0);
        // An insertion may span the whole interval — `c1` at the start, `c2` at the
        // end. Recursing into its middle re-asks the same question about the same
        // onsets with only the tempo label changed, and since every level fans out
        // three ways, an interval that keeps re-proposing itself reaches the depth
        // limit exponentially rather than linearly. It is also not a split: the
        // answer is one tempo over the interval, which is what a leaf is.
        if ins.c1 <= t0 + edge && ins.c2 >= t1 - edge {
            return vec![leaf_segment(onsets, t0, t1, ins.b_mid, config)];
        }
        let mut parts = Vec::new();
        if ins.c1 > t0 + edge {
            parts.extend(self.split_recursive(t0, ins.c1, ins.b_left, depth + 1));
        }
        if ins.c2 - ins.c1 >= edge {
            parts.extend(self.split_recursive(ins.c1, ins.c2, ins.b_mid, depth + 1));
        }
        if ins.c2 < t1 - edge {
            parts.extend(self.split_recursive(ins.c2, t1, ins.b_right, depth + 1));
        }
        if parts.is_empty() {
            vec![leaf_segment(onsets, t0, t1, parent_bpm, config)]
        } else {
            parts
        }
    }

    fn insert_from_neighborhood(
        &mut self,
        t0: f64,
        t1: f64,
        parent_bpm: f64,
        neighborhood: (f64, f64),
        neighborhoods: &[(f64, f64)],
    ) -> Option<IntervalIns> {
        let onsets = self.onsets;
        let drift_runs = self.drift.runs;
        let config = self.coarse.config;
        let bar = config.bar_seconds(parent_bpm);
        let a = (neighborhood.0 - 2.0 * bar).max(t0);
        let b = (neighborhood.1 + 2.0 * bar).min(t1);
        if b - a < 4.0 * 60.0 / parent_bpm.max(1.0) {
            return None;
        }

        let seed = onsets_in_range(onsets, neighborhood.0, neighborhood.1);
        let mut b_mid = self.coarse.fit(seed)?;
        // The seed is a couple of bars either side of a candidate change, and two
        // bars of onsets cannot separate 150 from 152 — so the gate below would
        // throw away every small change before it was ever a candidate. Ask the
        // residual curve what it measured here instead; it fitted a slope over the
        // whole run. `blend_hint` keeps folding in charge whenever the two answers
        // are far apart, which is exactly when the curve has aliased.
        let mid_hint = run_bpm_at(drift_runs, 0.5 * (neighborhood.0 + neighborhood.1));
        let blended = blend_hint(b_mid.bpm, mid_hint, config);
        if (blended - b_mid.bpm).abs() > 1e-9 {
            b_mid = score_bpm_local(seed, blended, config.half_beat_weight);
        }
        if bpm_close(b_mid.bpm, parent_bpm, config.merge_bpm_threshold) {
            return None;
        }
        let seed_bpm = b_mid.bpm;

        let edge = config.min_segment_beats * 60.0 / parent_bpm.max(1.0);
        let mut c1_cands: Vec<f64> = grid_times(
            t0,
            t1,
            parent_bpm,
            config.beats_per_bar,
            config.min_segment_beats,
        )
        .into_iter()
        .filter(|c| *c >= a && *c <= b)
        .collect();
        if a <= t0 + edge {
            c1_cands.insert(0, t0);
        }
        if c1_cands.is_empty() {
            c1_cands = grid_times(t0, t1, parent_bpm, 1.0, config.min_segment_beats)
                .into_iter()
                .filter(|c| *c >= a && *c <= b)
                .collect();
        }

        let mut best_c1 = None;
        let mut best_c1_score = f64::NEG_INFINITY;
        for c1 in &c1_cands {
            // The right-hand term is scored over `[c1, b]`, not `[c1, t1]`, so the
            // guard has to be about `b` — otherwise a candidate sitting at the very
            // edge of the window is judged on a handful of onsets, its term
            // collapses to nothing, and the objective degenerates into "how well
            // does the parent explain everything up to here", which is the null
            // hypothesis wearing a boundary's clothes. It wins by default, and the
            // real change point loses to a candidate that was never tested.
            // `edge` is the code's own statement of how much music is enough.
            if b.min(t1) - *c1 < edge {
                continue;
            }
            let left = onsets_in_range(onsets, t0, *c1);
            let rest = onsets_in_range(onsets, *c1, b.min(t1));
            let s_left = if *c1 > t0 + 1e-9 {
                grid_score(left, parent_bpm, t0)
            } else {
                0.0
            };
            let score = s_left + grid_score(rest, b_mid.bpm, *c1);
            if score > best_c1_score {
                best_c1_score = score;
                best_c1 = Some(*c1);
            }
        }
        let mut c1 = best_c1?;
        c1 = refine_time_on_grid(
            onsets,
            RefineSpec {
                crude: c1,
                left_bpm: parent_bpm,
                right_bpm: b_mid.bpm,
                grid_bpm: parent_bpm,
                left_start: t0,
                right_end: b.min(t1),
                t0,
                t1,
            },
            config,
        );

        let mid_bar = config.bar_seconds(b_mid.bpm);
        let mut c2_cands: Vec<f64> = grid_times(
            c1,
            t1,
            b_mid.bpm,
            config.beats_per_bar,
            config.min_segment_beats,
        )
        .into_iter()
        .filter(|c| *c <= b + 2.0 * mid_bar)
        .collect();
        for &(na, _) in neighborhoods {
            if na > c1 + edge && na < t1 - 1e-9 {
                c2_cands.push(na);
            }
        }
        c2_cands.push(t1);
        c2_cands.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        c2_cands.dedup_by(|x, y| (*x - *y).abs() < 1e-6);

        let mut best_c2 = None;
        let mut best_c2_score = f64::NEG_INFINITY;
        for c2 in &c2_cands {
            if *c2 - c1 < edge {
                continue;
            }
            let mid = onsets_in_range(onsets, c1, *c2);
            let right = onsets_in_range(onsets, *c2, t1);
            let score = grid_score(mid, b_mid.bpm, c1)
                + if t1 - *c2 > 1e-9 {
                    grid_score_free_phase(right, parent_bpm, *c2, config)
                } else {
                    0.0
                };
            if score > best_c2_score {
                best_c2_score = score;
                best_c2 = Some(*c2);
            }
        }
        let mut c2 = best_c2?;
        // A later neighborhood start is a valid *search* candidate, but if the
        // stretch from the seed to that start is a bar of near-silence, the score
        // does not fall — there is nothing to disagree with B_mid — and the
        // excursion is stretched until the next audible downbeat. Clip to the last
        // onset that is still contiguous at bar scale.
        let support_gap = SUPPORT_GAP_BARS * config.bar_seconds(b_mid.bpm);
        let supported = last_onset_supported(onsets, c1, c2, support_gap);
        if supported > c1 + edge && c2 - supported > support_gap {
            c2 = supported;
        }
        // Sparse parent-tempo onsets (a couple per bar) are not a time-gap, so the
        // clip above leaves them inside the mid. They then outvote the real
        // excursion when the interval is refit, and the insert is dropped as
        // "same BPM". Walk back while a trailing bar prefers the parent grid.
        c2 = trim_c2_to_mid_support(onsets, c1, c2, b_mid.bpm, parent_bpm, config);
        c2 = refine_time_on_grid(
            onsets,
            RefineSpec {
                crude: c2,
                left_bpm: b_mid.bpm,
                right_bpm: parent_bpm,
                grid_bpm: b_mid.bpm,
                left_start: c1,
                right_end: t1,
                t0,
                t1,
            },
            config,
        );
        c2 = snap_to_beat(c2, c1, b_mid.bpm).clamp(c1 + edge, t1);

        let left = onsets_in_range(onsets, t0, c1);
        let mid = onsets_in_range(onsets, c1, c2);
        let right = onsets_in_range(onsets, c2, t1);
        let fitted = self.coarse.fit(mid).map(|c| c.bpm).unwrap_or(seed_bpm);
        let b_mid = if bpm_close(fitted, parent_bpm, config.merge_bpm_threshold) {
            seed_bpm
        } else {
            blend_hint(fitted, run_bpm_at(drift_runs, 0.5 * (c1 + c2)), config)
        };
        if related_pulse(b_mid, parent_bpm) {
            return None;
        }
        if mid.len() < 8 {
            return None;
        }
        // The hypothesis is an *excursion*: parent | B_mid | parent. Folding the
        // leftover tail answers a different question — whatever later tempo
        // dominates `[c2, t1)` — and then the three-way score is "is the rest of
        // the song that tempo?", which recursion will ask. A 6 s bump in front of
        // a long 210 had its right side labelled 210 and lost to doing nothing.
        // A permanent change is the binary-split case `c2 ≈ t1`, where there is
        // no right child.
        let b_left = parent_bpm;
        let b_right = parent_bpm;
        let score = grid_score(left, b_left, t0)
            + grid_score(mid, b_mid, c1)
            + if t1 - c2 > 1e-9 {
                grid_score_free_phase(right, b_right, c2, config)
            } else {
                0.0
            };
        let s_mid_parent = grid_score_free_phase(mid, parent_bpm, c1, config).max(1e-9);
        let s_mid_new = grid_score_free_phase(mid, b_mid, c1, config);
        let local_gain = (s_mid_new - s_mid_parent) / s_mid_parent;

        Some(IntervalIns {
            c1,
            c2,
            b_left,
            b_mid,
            b_right,
            score,
            local_gain,
        })
    }
}

fn accept_interval_gain(
    ins: &IntervalIns,
    parent_bpm: f64,
    s_one: f64,
    config: &AnalyzerConfig,
) -> bool {
    let improvement = (ins.score - s_one) / s_one;
    let gain = ins.local_gain.max(improvement);
    if related_pulse(ins.b_mid, parent_bpm) {
        return false;
    }
    if gain < config.split_rel_gain {
        return false;
    }
    // Parent-pinned three-way vs parent-everywhere. With the tail labelled
    // parent rather than whatever later tempo folds out of it, a real
    // excursion is an improvement; a 5-onset 257 bar usually is not enough
    // to pay for itself once the neighbours are scored honestly.
    if ins.score + 1e-12 < s_one {
        return false;
    }
    !bpm_close(ins.b_mid, ins.b_left, config.merge_bpm_threshold)
        || !bpm_close(ins.b_mid, ins.b_right, config.merge_bpm_threshold)
}

struct RefineSpec {
    crude: f64,
    left_bpm: f64,
    right_bpm: f64,
    grid_bpm: f64,
    left_start: f64,
    right_end: f64,
    t0: f64,
    t1: f64,
}

fn refine_time_on_grid(onsets: &[Onset], spec: RefineSpec, config: &AnalyzerConfig) -> f64 {
    let RefineSpec {
        crude,
        left_bpm,
        right_bpm,
        grid_bpm,
        left_start,
        right_end,
        t0,
        t1,
    } = spec;
    if (crude - left_start).abs() < 1e-9 || (crude - right_end).abs() < 1e-9 {
        return crude;
    }
    let bar = config.bar_seconds(grid_bpm);
    let lo = (crude - 2.0 * bar).max(left_start);
    let hi = (crude + 2.0 * bar).min(right_end);
    let edge = config.min_segment_beats * 60.0 / grid_bpm.max(1.0);
    let beats = grid_times(left_start, right_end, grid_bpm, 1.0, 0.0);
    let mut best_t = crude;
    let mut best_s = f64::NEG_INFINITY;
    for c in beats {
        if c < lo || c > hi || c < t0 + edge || c > t1 - 1e-9 {
            continue;
        }
        // A refit at the search limit can move a cut two full bars into
        // a rest. Require a nearby attack to justify that displacement.
        if (c - crude).abs() >= 2.0 * bar - 1e-9
            && onsets_in_range(onsets, c - 0.5 * bar, c + 0.5 * bar).is_empty()
        {
            continue;
        }
        let left = onsets_in_range(onsets, left_start, c);
        let right = onsets_in_range(onsets, c, right_end.min(t1));
        let s = grid_score(left, left_bpm, left_start) + grid_score(right, right_bpm, c);
        if s > best_s {
            best_s = s;
            best_t = c;
        }
    }
    let snapped = snap_to_beat(best_t, left_start, left_bpm);
    if snapped > lo && snapped < hi {
        let left = onsets_in_range(onsets, left_start, snapped);
        let right = onsets_in_range(onsets, snapped, right_end.min(t1));
        let s = grid_score(left, left_bpm, left_start) + grid_score(right, right_bpm, snapped);
        if s >= best_s * 0.998 {
            return snapped;
        }
    }
    best_t
}

fn last_onset_supported(onsets: &[Onset], start: f64, end: f64, max_gap: f64) -> f64 {
    let slice = onsets_in_range(onsets, start, end + 1e-9);
    if slice.is_empty() {
        return start;
    }
    let mut last = start;
    let mut prev = slice[0].time;
    if prev - start <= max_gap {
        last = prev;
    }
    for o in slice.iter().skip(1) {
        if o.time - prev > max_gap {
            break;
        }
        last = o.time;
        prev = o.time;
    }
    last
}

fn trim_c2_to_mid_support(
    onsets: &[Onset],
    c1: f64,
    mut c2: f64,
    b_mid: f64,
    parent_bpm: f64,
    config: &AnalyzerConfig,
) -> f64 {
    let bar = config.bar_seconds(b_mid);
    let edge = config.min_segment_beats * 60.0 / b_mid.max(1.0);
    while c2 - bar >= c1 + edge {
        let last = onsets_in_range(onsets, c2 - bar, c2);
        if last.len() < 3 {
            c2 -= bar;
            continue;
        }
        let s_mid = grid_score_free_phase(last, b_mid, c2 - bar, config);
        let s_parent = grid_score_free_phase(last, parent_bpm, c2 - bar, config);
        if s_parent > s_mid {
            c2 -= bar;
        } else {
            break;
        }
    }
    c2
}

fn leaf_segment(
    onsets: &[Onset],
    t0: f64,
    t1: f64,
    parent_bpm: f64,
    config: &AnalyzerConfig,
) -> TempoSegment {
    let local = onsets_in_range(onsets, t0, t1);
    let bpm = fit_interval_tempo(local, config)
        .map(|c| c.bpm)
        .unwrap_or(parent_bpm);
    TempoSegment {
        start_time: t0,
        bpm,
        confidence: estimate_confidence(local, bpm, t0),
    }
}

fn best_split(
    onsets: &[Onset],
    t0: f64,
    t1: f64,
    parent_bpm: f64,
    neighborhoods: &[(f64, f64)],
    coarse: &mut CoarseFits<'_>,
) -> Option<SplitCand> {
    let config = coarse.config;
    let all = onsets_in_range(onsets, t0, t1);
    let one = coarse.fit(all)?;
    let s_one = grid_score(all, one.bpm, t0).max(1e-9);

    let bars = grid_times(
        t0,
        t1,
        parent_bpm,
        config.beats_per_bar,
        config.min_segment_beats,
    );
    let mut coarse_cs: Vec<f64> = bars
        .into_iter()
        .filter(|c| in_neighborhoods(*c, neighborhoods))
        .collect();
    if coarse_cs.is_empty() {
        coarse_cs = grid_times(
            t0,
            t1,
            parent_bpm,
            config.beats_per_bar,
            config.min_segment_beats,
        );
    }
    if coarse_cs.is_empty() {
        coarse_cs = grid_times(t0, t1, parent_bpm, 1.0, config.min_segment_beats);
    }

    let mut ranked: Vec<SplitCand> = Vec::new();
    for c0 in coarse_cs {
        if let Some(cand) = evaluate_split(onsets, t0, t1, c0, coarse) {
            ranked.push(cand);
        }
    }
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    ranked.truncate(3);

    let mut best: Option<SplitCand> = None;
    for cand in ranked {
        let refined = refine_split_on_left_beats(onsets, t0, t1, cand, coarse);
        let Some(refined) = refined else {
            continue;
        };
        let improvement = (refined.score - s_one) / s_one;
        let mut gain = improvement;
        if octave_or_near(refined.b1, refined.b2) && (refined.b1 - refined.b2).abs() > 1.0 {
            gain -= 0.05;
        }
        if gain < config.split_rel_gain {
            continue;
        }
        if bpm_close(refined.b1, refined.b2, config.merge_bpm_threshold) {
            continue;
        }
        if best
            .as_ref()
            .map(|b| refined.score > b.score)
            .unwrap_or(true)
        {
            best = Some(refined);
        }
    }
    best
}

fn evaluate_split(
    onsets: &[Onset],
    t0: f64,
    t1: f64,
    c: f64,
    coarse: &mut CoarseFits<'_>,
) -> Option<SplitCand> {
    let left = onsets_in_range(onsets, t0, c);
    let right = onsets_in_range(onsets, c, t1);
    let b1 = coarse.fit(left)?;
    let b2 = coarse.fit(right)?;
    if bpm_close(b1.bpm, b2.bpm, coarse.config.merge_bpm_threshold) {
        return None;
    }
    let score = grid_score(left, b1.bpm, t0) + grid_score(right, b2.bpm, c);
    Some(SplitCand {
        c,
        b1: b1.bpm,
        b2: b2.bpm,
        score,
    })
}

fn refine_split_on_left_beats(
    onsets: &[Onset],
    t0: f64,
    t1: f64,
    cand: SplitCand,
    coarse: &mut CoarseFits<'_>,
) -> Option<SplitCand> {
    let config = coarse.config;
    let bar = config.bar_seconds(cand.b1);
    let lo = (cand.c - 2.0 * bar).max(t0);
    let hi = (cand.c + 2.0 * bar).min(t1);
    let beats = grid_times(t0, t1, cand.b1, 1.0, config.min_segment_beats);
    let mut best = cand;
    for c in beats {
        if c < lo || c > hi {
            continue;
        }
        let left = onsets_in_range(onsets, t0, c);
        let right = onsets_in_range(onsets, c, t1);
        let score = grid_score(left, best.b1, t0) + grid_score(right, best.b2, c);
        if score > best.score {
            best.c = c;
            best.score = score;
        }
    }

    if let Some(refit) = evaluate_split(onsets, t0, t1, best.c, coarse) {
        best = refit;
    }

    let snapped = snap_to_beat(best.c, t0, best.b1);
    let edge = config.min_segment_beats * 60.0 / best.b1.max(1.0);
    if snapped > t0 + edge && snapped < t1 - edge {
        let left = onsets_in_range(onsets, t0, snapped);
        let right = onsets_in_range(onsets, snapped, t1);
        let score = grid_score(left, best.b1, t0) + grid_score(right, best.b2, snapped);
        if score >= best.score * 0.998 {
            best.c = snapped;
            best.score = score;
        }
    }
    Some(best)
}

fn in_neighborhoods(t: f64, neighborhoods: &[(f64, f64)]) -> bool {
    neighborhoods.iter().any(|(a, b)| t >= *a && t <= *b)
}

fn grid_times(start: f64, end: f64, bpm: f64, step_beats: f64, min_edge_beats: f64) -> Vec<f64> {
    let bpm = bpm.max(1.0);
    let beat = 60.0 / bpm;
    let step = beat * step_beats.max(1e-6);
    let edge = beat * min_edge_beats;
    let mut times = Vec::new();
    let mut n = 1i32;
    while n < 100_000 {
        let t = start + n as f64 * step;
        if t >= end - edge + 1e-9 {
            break;
        }
        if t - start >= edge - 1e-9 {
            times.push(t);
        }
        n += 1;
    }
    times
}

pub fn viterbi_path(windows: &[TempoWindow], config: &AnalyzerConfig) -> Vec<TempoState> {
    if windows.is_empty() {
        return Vec::new();
    }

    let n = windows.len();
    let k_max = windows
        .iter()
        .map(|w| w.candidates.len())
        .max()
        .unwrap_or(0);
    if k_max == 0 {
        return Vec::new();
    }

    let mut dp = vec![vec![f64::NEG_INFINITY; k_max]; n];
    let mut prev = vec![vec![0usize; k_max]; n];

    for (i, window) in windows.iter().enumerate() {
        let max_s = window
            .candidates
            .iter()
            .map(|c| c.score)
            .fold(1e-9, f64::max);
        if i == 0 {
            for (j, cand) in window.candidates.iter().enumerate() {
                dp[i][j] = cand.score / max_s;
            }
            continue;
        }
        for (j, cand) in window.candidates.iter().enumerate() {
            let emit = cand.score / max_s;
            let mut best = f64::NEG_INFINITY;
            let mut best_k = 0usize;
            for (k, prev_cand) in windows[i - 1].candidates.iter().enumerate() {
                if dp[i - 1][k].is_infinite() {
                    continue;
                }
                let score =
                    dp[i - 1][k] - transition_penalty(prev_cand.bpm, cand.bpm, config) + emit;
                if score > best {
                    best = score;
                    best_k = k;
                }
            }
            dp[i][j] = best;
            prev[i][j] = best_k;
        }
    }

    let mut last_j = 0usize;
    let mut last_s = f64::NEG_INFINITY;
    for (j, s) in dp[n - 1].iter().enumerate() {
        if *s > last_s {
            last_s = *s;
            last_j = j;
        }
    }
    if !last_s.is_finite() {
        return windows
            .iter()
            .enumerate()
            .map(|(i, w)| TempoState {
                window_index: i,
                bpm: w.candidates.first().map(|c| c.bpm).unwrap_or(0.0),
                score: w.candidates.first().map(|c| c.score).unwrap_or(0.0),
            })
            .collect();
    }

    let mut path = vec![
        TempoState {
            window_index: 0,
            bpm: 0.0,
            score: 0.0,
        };
        n
    ];
    let mut j = last_j;
    for i in (0..n).rev() {
        if windows[i].candidates.is_empty() {
            continue;
        }
        j = j.min(windows[i].candidates.len() - 1);
        let cand = &windows[i].candidates[j];
        path[i] = TempoState {
            window_index: i,
            bpm: cand.bpm,
            score: cand.score,
        };
        if i > 0 {
            j = prev[i][j];
        }
    }
    path
}

fn transition_penalty(b1: f64, b2: f64, config: &AnalyzerConfig) -> f64 {
    if b1 <= 0.0 || b2 <= 0.0 {
        return 10.0;
    }
    let mut best_d = f64::INFINITY;
    let mut best_k = 0i32;
    for k in -2i32..=2 {
        let d = (b2 / b1 * 2f64.powi(k)).log2().abs();
        if d < best_d {
            best_d = d;
            best_k = k;
        }
    }
    let mut p = config.tempo_change_lambda * best_d;
    if best_k != 0 {
        p += config.octave_switch_penalty;
    }
    if (b1 - b2).abs() < config.merge_bpm_threshold {
        p *= 0.05;
    }
    p
}

pub fn path_to_segments(
    windows: &[TempoWindow],
    path: &[TempoState],
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    if path.is_empty() || windows.is_empty() {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut cur_bpm = path[0].bpm;
    let mut cur_start = windows[0].start;
    let mut scores = vec![path[0].score];

    for i in 1..path.len() {
        if bpm_close(path[i].bpm, cur_bpm, config.merge_bpm_threshold) {
            scores.push(path[i].score);
            continue;
        }
        segments.push(TempoSegment {
            start_time: cur_start,
            bpm: cur_bpm,
            confidence: mean_f32(&scores),
        });
        cur_bpm = path[i].bpm;
        cur_start = windows[i].start;
        scores = vec![path[i].score];
    }
    segments.push(TempoSegment {
        start_time: cur_start,
        bpm: cur_bpm,
        confidence: mean_f32(&scores),
    });
    merge_short_segments(
        segments,
        windows.last().map(|w| w.end).unwrap_or(0.0),
        config,
    )
}

fn bpm_close(a: f64, b: f64, threshold: f64) -> bool {
    (a - b).abs() <= threshold.max(0.008 * a.max(b))
}

/// Pulse grouping of the same tempo, not a new one. Inserting 95 into 190 or
/// 63 into 190 is the octave/triplet question, which `split_halftime` owns.
fn related_pulse(bpm: f64, parent: f64) -> bool {
    if octave_or_near(bpm, parent) {
        return true;
    }
    let r = bpm.max(parent) / bpm.min(parent).max(1e-9);
    (r - 3.0).abs() < 0.08
}

fn mean_f32(scores: &[f64]) -> f32 {
    if scores.is_empty() {
        return 0.0;
    }
    (scores.iter().sum::<f64>() / scores.len() as f64) as f32
}

/// Absorb non-initial segments with fewer than 4 onsets (no rhythmic support,
/// e.g. a trailing reverb sliver after the last attack) into the preceding segment.
pub(crate) fn prune_unsupported_segments(
    onsets: &[Onset],
    mut segments: Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    if segments.len() < 2 {
        return segments;
    }
    let mut i = 1;
    while i < segments.len() {
        let start = segments[i].start_time;
        let end = segments
            .get(i + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        if onsets_in_range(onsets, start, end).len() < 4 {
            segments.remove(i);
            continue;
        }
        i += 1;
    }
    collapse_similar_segments(segments, config)
}

pub fn merge_short_segments(
    mut segments: Vec<TempoSegment>,
    last_t: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    if segments.len() < 2 {
        return segments;
    }
    let mut i = 0;
    while i < segments.len() {
        let start = segments[i].start_time;
        let end = segments.get(i + 1).map(|s| s.start_time).unwrap_or(last_t);
        let beats = (end - start) * segments[i].bpm / 60.0;
        if beats + 1e-6 < config.min_segment_beats && segments.len() > 1 {
            let neighbor = if i == 0 { 1 } else { i - 1 };
            if neighbor < segments.len() {
                if neighbor < i {
                    segments.remove(i);
                } else {
                    segments[i + 1].start_time = segments[i].start_time;
                    segments.remove(i);
                }
                continue;
            }
        }
        i += 1;
    }
    collapse_similar_segments(segments, config)
}

pub fn refit_segments(
    onsets: &[Onset],
    segments: &mut [TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) {
    for i in 0..segments.len() {
        let start = segments[i].start_time;
        let end = segments
            .get(i + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let local = onsets_in_range(onsets, start, end);
        if let Some(fit) = fit_interval_tempo(local, config) {
            let previous = segments[i].bpm;
            let bpm = if octave_or_near(previous, fit.bpm) && (previous - fit.bpm).abs() >= 1.0 {
                refit_related_bpm(local, start, previous, fit.bpm, config)
            } else {
                fit.bpm
            };
            if (config.bpm_min..=config.bpm_max).contains(&bpm) {
                segments[i].bpm = bpm;
            }
        }
        segments[i].confidence = estimate_confidence(local, segments[i].bpm, start);
    }
}

fn refit_related_bpm(
    onsets: &[Onset],
    start: f64,
    previous: f64,
    fitted: f64,
    config: &AnalyzerConfig,
) -> f64 {
    let range = config.bpm_min..=config.bpm_max;
    let octave = fitted * if previous > fitted { 2.0 } else { 0.5 };
    let related = fold_related_bpm(fitted, previous);
    if related == octave || !range.contains(&related) {
        return octave;
    }
    let fallback = if range.contains(&octave) {
        octave
    } else {
        previous
    };
    // Score eighth-note alignment without rewarding a denser pulse for
    // labeling more attacks as whole beats. Require a majority of the onset
    // strength to gain alignment before changing the usual octave refit.
    let alignment = |bpm| beat_only_score(onsets, 30.0 / bpm, start);
    let strength: f64 = onsets.iter().map(|o| f64::from(o.strength)).sum();
    if alignment(related) - alignment(fallback) > strength * 0.5 {
        related
    } else {
        octave
    }
}

pub fn collapse_similar_segments(
    mut segments: Vec<TempoSegment>,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    let mut i = 1;
    while i < segments.len() {
        if bpm_close(
            segments[i].bpm,
            segments[i - 1].bpm,
            config.merge_bpm_threshold,
        ) {
            segments.remove(i);
        } else {
            i += 1;
        }
    }
    segments
}

/// Absorb a related-pulse sliver into the tempo that surrounds it.
///
/// Folding a noisy bar of 190 can report 128 or 256; `split_halftime` can
/// isolate a sparse hole as 95. Neither is a tempo change. A halved
/// *section* — long enough to be one, sitting at the end of its parent —
/// is left for `split_halftime`.
pub fn collapse_related_pulses(
    mut segments: Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    let mut i = 1;
    while i + 1 < segments.len() {
        let left = segments[i - 1].bpm;
        let mid = segments[i].bpm;
        let right = segments[i + 1].bpm;
        let mid_t0 = segments[i].start_time;
        let mid_t1 = segments[i + 1].start_time;
        let left_dur = mid_t0 - segments[i - 1].start_time;
        let mid_dur = mid_t1 - mid_t0;
        let right_end = segments
            .get(i + 2)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let right_dur = right_end - mid_t1;
        let mid_beats = mid_dur * mid / 60.0;
        // A 4-onset hole between two stretches of the same tempo is not a
        // change — the insert path already refuses to create one. 95|190|95
        // is the opposite (the sides are the octave error), so only absorb
        // the middle when it is shorter than both neighbours.
        if bpm_close(left, right, config.merge_bpm_threshold)
            && (mid_beats + 1e-6 < 8.0
                || (related_pulse(mid, left)
                    && related_pulse(mid, right)
                    && mid_dur + 1e-6 < left_dur
                    && mid_dur + 1e-6 < right_dur))
        {
            segments.remove(i);
            continue;
        }
        i += 1;
    }

    // A short slower related pulse in front of its double is the same hole
    // after a neighbour has isolated it (210 then 95 then 190). A long halved
    // section before a doubling is a real change and stays.
    i = 0;
    while i + 1 < segments.len() {
        let a = segments[i].bpm;
        let b = segments[i + 1].bpm;
        let bars = (segments[i + 1].start_time - segments[i].start_time) / config.bar_seconds(a);
        if related_pulse(a, b) && a < b * 0.75 && bars < config.stability_window_bars {
            segments[i + 1].start_time = segments[i].start_time;
            segments.remove(i);
            continue;
        }
        i += 1;
    }

    // Trailing short half: 190 then 95 then 210 is the same hole on the
    // other side of the parent. Absorb it so a 190 resume is not left as
    // an octave sliver in front of the next climb.
    i = 0;
    while i + 1 < segments.len() {
        let a = segments[i].bpm;
        let b = segments[i + 1].bpm;
        let end = segments
            .get(i + 2)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let bars = (end - segments[i + 1].start_time) / config.bar_seconds(b);
        if related_pulse(a, b) && b < a * 0.75 && bars < config.stability_window_bars {
            segments.remove(i + 1);
            continue;
        }
        i += 1;
    }
    collapse_similar_segments(segments, config)
}

/// Weaker-parity over stronger-parity beat energy across `[a, b)`.
///
/// 1.0 means both parities are played equally — the grid is fully occupied.
/// Near 0 means only every other beat carries anything, which is what a
/// halftime section looks like measured against the faster grid.
fn parity_ratio(energy: &[f64], a: usize, b: usize) -> f64 {
    let (mut even, mut odd) = (0.0f64, 0.0f64);
    for (j, e) in energy.iter().enumerate().take(b.min(energy.len())).skip(a) {
        if j % 2 == 0 {
            even += *e;
        } else {
            odd += *e;
        }
    }
    let hi = even.max(odd);
    if hi <= 1e-9 {
        1.0
    } else {
        even.min(odd) / hi
    }
}

/// How far apart the two parities' per-beat energies are, in standard errors.
///
/// `parity_ratio` says how large the gap is; this says whether it is real. The
/// two are different questions and a single threshold cannot answer both: a
/// beat is played or not, so over a couple of dozen beats the ratio swings
/// wildly, and at realistic dropout an evenly played stretch reaches 0.5 by
/// chance every few hundred beats — often enough that the run merger glues the
/// trips into a candidate long enough to pass the length floor. A short region
/// therefore has to be more lopsided than a long one to mean anything, which
/// is exactly what dividing by a standard error expresses.
fn parity_separation(energy: &[f64], a: usize, b: usize) -> f64 {
    let mut side = [Vec::new(), Vec::new()];
    for (j, e) in energy.iter().enumerate().take(b.min(energy.len())).skip(a) {
        side[j % 2].push(*e);
    }
    let stats = |v: &Vec<f64>| {
        let n = v.len() as f64;
        if n < 2.0 {
            return None;
        }
        let mean = v.iter().sum::<f64>() / n;
        let var = v.iter().map(|e| (e - mean) * (e - mean)).sum::<f64>() / (n - 1.0);
        Some((mean, var / n))
    };
    let (Some((m0, v0)), Some((m1, v1))) = (stats(&side[0]), stats(&side[1])) else {
        return 0.0;
    };
    let se = (v0 + v1).sqrt();
    if se <= 1e-9 {
        // No variance at all: either parity is uniformly empty or uniformly
        // played, so the gap is as certain as it can be.
        return if (m0 - m1).abs() > 1e-9 {
            f64::INFINITY
        } else {
            0.0
        };
    }
    (m0 - m1).abs() / se
}

/// Which parity of `[a, b)` carries the beats.
fn parity_energy_favours_odd(energy: &[f64], a: usize, b: usize) -> bool {
    let (mut even, mut odd) = (0.0f64, 0.0f64);
    for (j, e) in energy.iter().enumerate().take(b.min(energy.len())).skip(a) {
        if j % 2 == 0 {
            even += *e;
        } else {
            odd += *e;
        }
    }
    odd > even
}

/// Where the beats that the halved grid does *not* have stop (or start) being
/// played, as a beat index of the played parity.
///
/// Only the off-parity beats carry the signal: the played ones are occupied on
/// both sides of the change and contribute nothing but their dropout. Over
/// `[lo, hi)` those beats read as "occupied, then empty" (`down`) or the
/// reverse, so the change is the maximum of the cumulative sum of their
/// energies with the region mean removed — the maximum-likelihood location of a
/// single step. Every beat in the region votes, which is the point: a window
/// contrast is decided by the handful of beats inside it, and at these dropout
/// rates one missing beat beside the change outweighs the step itself.
fn parity_step(energy: &[f64], lo: usize, hi: usize, parity: usize, down: bool) -> Option<usize> {
    let off: Vec<(usize, f64)> = (lo.max(1)..hi.min(energy.len()))
        .filter(|k| k % 2 != parity % 2)
        // Emphasize strong attacks over weak subdivisions when locating the
        // step. Both can occupy off-parity slots after the change.
        .map(|k| (k, energy[k].min(1.0).powi(2)))
        .collect();
    if off.len() < 4 {
        return None;
    }
    let mean = off.iter().map(|(_, e)| *e).sum::<f64>() / off.len() as f64;
    let mut acc = 0.0f64;
    let mut best = (f64::NEG_INFINITY, None);
    for (k, e) in off {
        // The boundary sits on the played-parity beat just before this one:
        // from there on, off-parity beats belong to the half-empty side.
        let value = if down { acc } else { -acc };
        if value > best.0 {
            best = (value, Some(k - 1));
        }
        acc += e - mean;
    }
    best.1
}

/// Onset energy sitting on each beat of the grid `(start, period)`.
fn beat_energies(onsets: &[Onset], start: f64, period: f64, n: usize) -> Vec<f64> {
    let tol = 0.12 * period;
    let mut out = vec![0.0f64; n];
    for onset in onsets {
        let x = (onset.time - start) / period;
        let k = x.round();
        if k < 0.0 || k >= n as f64 || ((x - k) * period).abs() > tol {
            continue;
        }
        out[k as usize] += f64::from(onset.strength);
    }
    // A loud accent should contribute at most one typical occupied beat.
    // Keep quieter hits weighted, since subdivisions are often weaker.
    let mut occupied: Vec<_> = out.iter().copied().filter(|&energy| energy > 0.0).collect();
    if !occupied.is_empty() {
        let mid = occupied.len() / 2;
        let (_, ceiling, _) = occupied.select_nth_unstable_by(mid, f64::total_cmp);
        for energy in &mut out {
            *energy = energy.min(*ceiling);
        }
    }
    out
}

/// Split out stretches where only every other beat of a segment's grid plays.
///
/// Nothing else in the pipeline can find these. Every beat of `B/2` is also a
/// beat of `B`, so the two grids predict onsets equally well and every
/// fit-quality test in the splitter — grid score, fold score, the residual
/// curve — comes out exactly tied. What separates them is *occupancy*: at `B`,
/// half the beats are empty. That is a parsimony judgement rather than a fit
/// one, which is why it needs a pass of its own rather than another term in the
/// split objective.
///
/// The line between "halftime" and "a sparse section of the same tempo" is the
/// same one `resolve_octave` already draws, so it is drawn with the same
/// constant here.
pub fn split_halftime(
    onsets: &[Onset],
    segments: &[TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    // Half-width of the occupancy window, in beats. Wide enough that dropout
    // cannot make an evenly-played stretch look like every-other-beat: at 15%
    // dropout a nine-beat window swings far enough to trip the ratio by chance,
    // and every such trip is a spurious segment.
    const W: usize = 8;
    let mut out: Vec<TempoSegment> = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let start = seg.start_time;
        let end = segments
            .get(i + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let period = 60.0 / seg.bpm.max(1.0);
        let n = ((end - start) / period).floor() as usize;
        // Halving must leave a legal tempo, and both halves must be able to
        // hold a segment, or there is nothing to find.
        if seg.bpm * 0.5 < config.bpm_min || n < (4.0 * config.min_segment_beats) as usize {
            out.push(seg.clone());
            continue;
        }

        let energy = beat_energies(onsets, start, period, n);
        let sparse: Vec<bool> = (0..n)
            .map(|k| {
                parity_ratio(&energy, k.saturating_sub(W), (k + W + 1).min(n))
                    < config.octave_uniformity_min
            })
            .collect();

        // Maximal runs of sparse beats, long enough to be a segment at B/2.
        // Runs separated by less than that are one run with a bar of fills in
        // the middle, not two halftime sections.
        let min_run = (2.0 * config.min_segment_beats).ceil() as usize;
        let mut cuts: Vec<(usize, usize)> = Vec::new();
        let mut k = 0usize;
        while k < n {
            if !sparse[k] {
                k += 1;
                continue;
            }
            let s = k;
            while k < n && sparse[k] {
                k += 1;
            }
            match cuts.last_mut() {
                Some(last) if s - last.1 < min_run => last.1 = k,
                _ => cuts.push((s, k)),
            }
        }
        cuts.retain(|(s, e)| e - s >= min_run);
        if cuts.is_empty() {
            out.push(seg.clone());
            continue;
        }

        let mut cursor = 0usize;
        let mut split_any = false;
        for (c, &(s, e)) in cuts.iter().enumerate() {
            // The sliding window flags where to look; the run as a whole decides.
            // A local dip is what dropout looks like — a section really played at
            // half tempo stays lopsided across its entire length.
            if parity_ratio(&energy, s, e) >= config.octave_uniformity_min {
                continue;
            }
            // Which beats of the fast grid survive into the halved one. Decided
            // over the whole run, where the majority is overwhelming, rather
            // than at the edge, where it is one beat against one other.
            let parity = usize::from(parity_energy_favours_odd(&energy, s, e));

            // A centred window only trips once the halftime stretch has filled
            // it, so the run it reports is inset by about its half-width. Put
            // the edges back by locating the occupancy step itself, over the
            // whole stretch this cut owns — from where the last one ended to
            // where the next one begins.
            let hi = cuts.get(c + 1).map(|(s, _)| *s).unwrap_or(n);
            let s = parity_step(&energy, cursor, hi, parity, true).unwrap_or(s);
            let e = if e >= n {
                n
            } else {
                parity_step(&energy, s + 1, hi, parity, false)
                    .unwrap_or(e)
                    .min(n)
            };
            if s < cursor || e > n || e <= s || e - s < min_run {
                continue;
            }
            // Sparse then dense again in the same segment is a hole in B, not a
            // drop to B/2. A real halftime section stays lopsided until this
            // segment ends — the next tempo change is a different split.
            if e + min_run <= n && parity_ratio(&energy, e, n) >= config.octave_uniformity_min {
                continue;
            }
            // The decision, taken on the interval that will actually be emitted.
            // The window test is a detector and is deliberately loose: at 15%
            // dropout an evenly played stretch trips it by chance every few
            // hundred beats, and the merge rule above then glues scattered trips
            // into a run long enough to clear the length floor. What separates
            // those from a real halftime section is what happens when the edges
            // are put back — a noise run pulls in the dense beats around it and
            // its ratio climbs, a real one only gets cleaner.
            if parity_ratio(&energy, s, e) >= config.octave_uniformity_min
                || parity_separation(&energy, s, e) < config.octave_evidence_min
            {
                continue;
            }
            if s > cursor {
                out.push(TempoSegment {
                    start_time: start + cursor as f64 * period,
                    bpm: seg.bpm,
                    confidence: seg.confidence,
                });
            }
            out.push(TempoSegment {
                start_time: start + s as f64 * period,
                bpm: seg.bpm * 0.5,
                confidence: seg.confidence,
            });
            cursor = e;
            split_any = true;
        }
        if !split_any {
            out.push(seg.clone());
        } else if cursor < n {
            out.push(TempoSegment {
                start_time: start + cursor as f64 * period,
                bpm: seg.bpm,
                confidence: seg.confidence,
            });
        }
    }
    out
}

/// Absorb a brief doubled pulse at the opening when both the onset evidence
/// and the following sustained grid support the same slower phase.
pub(crate) fn merge_opening_double(
    onsets: &[Onset],
    segments: &mut Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) {
    let [first, second, ..] = segments.as_slice() else {
        return;
    };
    let bar = config.bar_seconds(second.bpm);
    let end = segments.get(2).map_or(duration, |s| s.start_time);
    if first.bpm <= second.bpm
        || !bpm_close(first.bpm * 0.5, second.bpm, config.merge_bpm_threshold)
        || second.start_time - first.start_time >= bar
        || end - second.start_time < config.stability_window_bars * bar
    {
        return;
    }
    let anchor = snap_to_beat(first.start_time, second.start_time, second.bpm);
    if anchor < 0.0 || (anchor - first.start_time).abs() > config.change_min_separation {
        return;
    }
    let period = 60.0 / first.bpm;
    let n = ((second.start_time - first.start_time) / period).ceil() as usize;
    let opening = onsets_in_range(onsets, first.start_time, second.start_time);
    let energy = beat_energies(opening, first.start_time, period, n);
    if parity_ratio(&energy, 0, n) >= config.octave_uniformity_min
        || parity_energy_favours_odd(&energy, 0, n)
    {
        return;
    }
    segments[1].start_time = anchor;
    segments.remove(0);
}

/// Curve crossing closest to `t` within `(lo, hi)`.
fn nearest_crossing(crossings: &[f64], t: f64, lo: f64, hi: f64) -> Option<f64> {
    crossings
        .iter()
        .copied()
        .filter(|x| *x > lo && *x < hi)
        .min_by(|a, b| {
            (a - t)
                .abs()
                .partial_cmp(&(b - t).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

pub fn refine_change_points(
    onsets: &[Onset],
    segments: &mut [TempoSegment],
    duration: f64,
    crossings: &[f64],
    config: &AnalyzerConfig,
) {
    if segments.len() < 2 {
        return;
    }
    for i in 0..segments.len() - 1 {
        let b1 = segments[i].bpm;
        let b2 = segments[i + 1].bpm;
        let left_start = segments[i].start_time;
        let right_end = segments
            .get(i + 2)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let bar = config.bar_seconds(b1.max(b2));
        let p1 = 60.0 / b1.max(1.0);

        // Moving the boundary by one beat displaces the incoming grid by
        // |60/b1 - 60/b2|. For 150 → 152 that is 5 ms — under the jitter, so
        // every candidate scores the same and the winner is whichever way the
        // noise fell. That blindness is not a function of distance: a local
        // search is uninformative here wherever it looks, so there is nothing
        // to be gained by scoring at all. The residual curve fits both tempi
        // over the whole track and does not share the blindness; take its
        // crossing and let the outgoing grid decide which beat it is.
        let separation = (p1 - 60.0 / b2.max(1.0)).abs();
        let crude = segments[i + 1].start_time;
        if separation < config.change_min_separation {
            if let Some(x) = nearest_crossing(crossings, crude, left_start, right_end) {
                let k = ((x - left_start) / p1).round();
                let c = left_start + k * p1;
                if c > left_start + 1e-3 && c < right_end - 1e-3 {
                    segments[i + 1].start_time = c;
                    continue;
                }
            }
        }

        let search = CHANGE_SEARCH_BARS * bar;
        let lo = (crude - search).max(left_start + 1e-3);
        let hi = (crude + search).min(right_end - 1e-3);
        if hi <= lo {
            continue;
        }

        // A change lands on a beat of the *outgoing* grid — that is what keeps
        // the map non-drifting, and it is also the only way to break an exact
        // degeneracy in the objective. Anchoring the incoming grid one of its
        // own periods early predicts the identical beat set: the phantom beat
        // falls in the gap the outgoing grid had already left. A continuous
        // search therefore scores `c_true` and `c_true - 60/b2` the same and
        // picks either, which is precisely the one-beat error we see. So make
        // the outgoing grid's beats the search space rather than a post-hoc
        // snap of a continuous winner.
        let k_lo = ((lo - left_start) / p1).ceil() as i64;
        let k_hi = ((hi - left_start) / p1).floor() as i64;
        let mut best_c = crude;
        let mut best_e = f64::INFINITY;
        for k in k_lo..=k_hi {
            let c = left_start + k as f64 * p1;
            if c <= lo || c >= hi {
                continue;
            }
            let e = change_error(onsets, left_start, right_end, c, b1, b2);
            if e < best_e {
                best_e = e;
                best_c = c;
            }
        }
        if best_e.is_finite() {
            segments[i + 1].start_time = best_c;
        }
    }

    for seg in segments.iter_mut() {
        let end_hint = duration;
        let local = onsets_in_range(onsets, seg.start_time, (seg.start_time + 8.0).min(end_hint));
        seg.confidence = estimate_confidence(local, seg.bpm, seg.start_time);
    }
}

fn change_error(
    onsets: &[Onset],
    left_start: f64,
    right_end: f64,
    c: f64,
    b1: f64,
    b2: f64,
) -> f64 {
    let left = onsets_in_range(onsets, left_start, c);
    let right = onsets_in_range(onsets, c, right_end);
    grid_error(left, b1, left_start) + grid_error(right, b2, c)
}

/// Join residual-curve pieces to the outgoing beat grid when onsets support it.
pub(crate) fn align_segment_grids(
    onsets: &[Onset],
    segments: &mut [TempoSegment],
    duration: f64,
    config: &AnalyzerConfig,
) {
    for i in 1..segments.len() {
        let left = &segments[i - 1];
        let right = &segments[i];
        let end = segments
            .get(i + 1)
            .map(|seg| seg.start_time)
            .unwrap_or(duration);
        let beat = 60.0 / left.bpm;
        let nearest = snap_to_beat(right.start_time, left.start_time, left.bpm);
        if (nearest - right.start_time).abs() <= config.change_refine_fine {
            continue;
        }

        let min_bpm = (right.bpm - config.drift_hint_tolerance).max(config.bpm_min);
        let max_bpm = (right.bpm + config.drift_hint_tolerance).min(config.bpm_max);
        let separation = (beat - 60.0 / right.bpm).abs();
        let search_beats = if separation >= config.change_min_separation {
            (CHANGE_SEARCH_BARS * config.beats_per_bar).ceil() as i32
        } else {
            1
        };
        let current_score = -change_error(
            onsets,
            left.start_time,
            end,
            right.start_time,
            left.bpm,
            right.bpm,
        );
        let mut best = (current_score, right.start_time, right.bpm);
        for delta in -search_beats..=search_beats {
            let cut = nearest + f64::from(delta) * beat;
            if cut < left.start_time + (config.min_segment_beats - 1e-6) * beat || cut >= end {
                continue;
            }
            let local = onsets_in_range(onsets, cut, end);
            if local.len() < 4 {
                continue;
            }
            let left_score = grid_score(
                onsets_in_range(onsets, left.start_time, cut),
                left.bpm,
                left.start_time,
            );
            // The BPM stride keeps the grid's last beat within 0.02 beats
            // between trials, even when the incoming segment is long.
            let step = (1.2 / (end - cut)).min(0.05);
            let low = min_bpm.max(config.min_segment_beats * 60.0 / (end - cut));
            let mut bpm = low;
            while bpm <= max_bpm {
                let score = left_score + grid_score(local, bpm, cut);
                if score > best.0 {
                    best = (score, cut, bpm);
                }
                bpm += step;
            }
        }
        segments[i].start_time = best.1;
        segments[i].bpm = best.2;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        collapse_related_pulses, is_constant_tempo, map_from_monitor, merge_opening_double,
        parity_step, peel_by_local_drift, refine_change_points, refit_related_bpm, refit_segments,
        sliding_windows, split_halftime,
    };
    use crate::config::AnalyzerConfig;
    use crate::types::{Onset, TempoCandidate, TempoSegment};

    #[test]
    fn related_refit_keeps_the_anchor_when_halving_misses_the_onsets() {
        let config = AnalyzerConfig {
            bpm_max: 400.0,
            ..AnalyzerConfig::default()
        };
        let displaced = grid_onsets(90.0, 1.0 / 12.0, 16.0);
        assert_eq!(
            refit_related_bpm(&displaced, 0.0, 360.0, 90.0, &config),
            360.0
        );

        let shared = grid_onsets(90.0, 0.0, 16.0);
        assert_eq!(refit_related_bpm(&shared, 0.0, 360.0, 90.0, &config), 180.0);
    }

    #[test]
    fn weak_subdivisions_after_halftime_do_not_delay_the_cut() {
        let energy: Vec<_> = (0..24)
            .flat_map(|pair| {
                let offbeat = if pair < 8 {
                    0.9
                } else if pair < 10 {
                    0.52
                } else {
                    0.0
                };
                [0.9, offbeat]
            })
            .collect();
        assert_eq!(parity_step(&energy, 0, energy.len(), 0, true), Some(16));
    }

    #[test]
    fn merges_an_opening_double_when_the_onsets_support_the_following_phase() {
        let config = AnalyzerConfig::default();
        let original = [(0.1, 300.0), (1.3, 150.0)].map(|(start_time, bpm)| TempoSegment {
            start_time,
            bpm,
            confidence: 1.0,
        });
        let onsets = grid_onsets(150.0, 0.1, 30.0);
        let mut aligned = original.to_vec();
        merge_opening_double(&onsets, &mut aligned, 30.0, &config);
        assert_eq!(aligned.len(), 1);
        assert!((aligned[0].start_time - 0.1).abs() < 1e-9);

        let mut shifted = original.to_vec();
        shifted[0].start_time += 0.2;
        merge_opening_double(&onsets, &mut shifted, 30.0, &config);
        assert_eq!(shifted.len(), 2);

        let strong_fast_beats = grid_onsets(300.0, 0.1, 1.3);
        let mut dense = original.to_vec();
        merge_opening_double(&strong_fast_beats, &mut dense, 30.0, &config);
        assert_eq!(dense.len(), 2);
    }

    fn grid_onsets(bpm: f64, start: f64, end: f64) -> Vec<Onset> {
        let period = 60.0 / bpm;
        let mut t = start;
        let mut out = Vec::new();
        while t < end {
            out.push(Onset {
                time: t,
                strength: 1.0,
            });
            t += period;
        }
        out
    }

    #[test]
    fn local_drift_keeps_the_original_map_when_one_piece_is_out_of_range() {
        let config = AnalyzerConfig::default();
        for (first, second, split, next) in [
            (303.0, 292.0, 20.0_f64, None),
            (292.0, 303.0, 20.0, None),
            (303.0, 292.0, 15.0, Some(20.0)),
            (57.0, 64.0, 40.0, None),
        ] {
            let end = 2.0 * split.max(20.0_f64);
            let mut onsets = grid_onsets(first, 0.0, split);
            onsets.extend(grid_onsets(second, split, end));
            let parent = if first < 60.0 { 62.0 } else { 298.0 };
            let mut original = vec![TempoSegment {
                start_time: 0.0,
                bpm: parent,
                confidence: 1.0,
            }];
            if let Some(start_time) = next {
                original.push(TempoSegment {
                    start_time,
                    bpm: second,
                    confidence: 1.0,
                });
            }
            let revised = peel_by_local_drift(
                &onsets,
                &original,
                end,
                if next.is_some() { second } else { 190.0 },
                &config,
            );
            let map = |segments: &[TempoSegment]| {
                segments
                    .iter()
                    .map(|s| (s.start_time, s.bpm))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                map(&revised),
                map(&original),
                "{first} BPM → {second} BPM, next {next:?}"
            );
        }
    }

    #[test]
    fn local_drift_keeps_a_four_beat_tail_at_its_own_bpm() {
        let config = AnalyzerConfig::default();
        let tail = 26.224;
        let end = tail + 4.0 * 60.0 / 210.0;
        let original =
            [(0.0, 200.0), (19.2, 205.0), (tail, 210.0)].map(|(start_time, bpm)| TempoSegment {
                start_time,
                bpm,
                confidence: 1.0,
            });
        let mut onsets = grid_onsets(200.0, 0.0, 19.2);
        onsets.extend(grid_onsets(205.0, 19.2, tail));
        onsets.extend(grid_onsets(210.0, tail, end - 1e-6));
        let revised = peel_by_local_drift(&onsets, &original, end, 190.0, &config);
        let last = revised.last().unwrap();
        assert!(
            (last.start_time - tail).abs() < 0.025 && (last.bpm - 210.0).abs() < 1.0,
            "{revised:?}"
        );
    }

    fn monitor_and_split(
        onsets: &[Onset],
        duration: f64,
        offset: f64,
        global_bpm: f64,
        config: &AnalyzerConfig,
    ) -> Vec<crate::types::TempoSegment> {
        let bar = config.bar_seconds(global_bpm);
        let fb = TempoCandidate {
            bpm: global_bpm,
            phase: offset,
            score: 1.0,
        };
        let windows = sliding_windows(
            onsets,
            duration,
            config.local_window_bars * bar,
            config.local_hop_bars * bar,
            config,
            Some(&fb),
        );
        let curve = crate::drift::drift_curve(onsets, global_bpm, offset, duration, config);
        let dsegs = crate::drift::segment_drift(&curve, config);
        let hoods = crate::drift::drift_neighborhoods(&dsegs, config, global_bpm);
        let runs = crate::drift::drift_runs(&dsegs, config);
        let run_bpm: Vec<(f64, f64)> = runs.iter().map(|r| (r.start, r.bpm)).collect();
        let crossings: Vec<f64> = runs.iter().skip(1).map(|r| r.start).collect();
        let mut segs = map_from_monitor(
            onsets,
            duration,
            offset,
            global_bpm,
            &windows,
            super::DriftHints {
                neighborhoods: &hoods,
                runs: &run_bpm,
            },
            config,
        );
        refine_change_points(onsets, &mut segs, duration, &crossings, config);
        refit_segments(onsets, &mut segs, duration, config);
        segs = peel_by_local_drift(onsets, &segs, duration, global_bpm, config);
        refit_segments(onsets, &mut segs, duration, config);
        segs
    }

    #[test]
    fn constant_grid_takes_fast_path() {
        let onsets = grid_onsets(180.0, 0.1, 20.0);
        let config = AnalyzerConfig::default();
        let bar = config.bar_seconds(180.0);
        let windows = sliding_windows(
            &onsets,
            20.0,
            config.stability_window_bars * bar,
            config.stability_hop_bars * bar,
            &config,
            None,
        );
        assert!(is_constant_tempo(
            &windows,
            180.0,
            config.bpm_stability_threshold
        ));
    }

    #[test]
    fn bar_grid_split_captures_one_measure_change() {
        let config = AnalyzerConfig::default();
        let bpm_a = 180.0;
        let bpm_b = 200.0;
        let offset = 0.2;
        let bar_a = config.bar_seconds(bpm_a);
        let change = offset + 8.0 * bar_a;
        let mut onsets = grid_onsets(bpm_a, offset, change);
        onsets.extend(grid_onsets(
            bpm_b,
            change,
            change + 8.0 * config.bar_seconds(bpm_b),
        ));
        let duration = onsets.last().map(|o| o.time + 0.5).unwrap_or(change);
        let segs = monitor_and_split(&onsets, duration, offset, bpm_a, &config);
        assert!(
            segs.len() >= 2,
            "expected a tempo change, got {} segments {:?}",
            segs.len(),
            segs.iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
        let last = segs
            .iter()
            .find(|s| (s.bpm - bpm_b).abs() < 1.5)
            .unwrap_or(segs.last().unwrap());
        assert!(
            (last.bpm - bpm_b).abs() < 1.5,
            "second segment bpm {}",
            last.bpm
        );
        assert!(
            (last.start_time - change).abs() < bar_a * 1.25,
            "change at {}, got {}",
            change,
            last.start_time
        );
    }

    #[test]
    fn beat_grid_split_recovers_change_off_bar_line() {
        let config = AnalyzerConfig::default();
        let bpm_a = 180.0;
        let bpm_b = 200.0;
        let offset = 0.0;
        let beat = 60.0 / bpm_a;
        let change = offset + 8.0 * config.bar_seconds(bpm_a) + 5.0 * beat;
        let mut onsets = grid_onsets(bpm_a, offset, change);
        onsets.extend(grid_onsets(
            bpm_b,
            change,
            change + 8.0 * config.bar_seconds(bpm_b),
        ));
        let duration = onsets.last().map(|o| o.time + 0.5).unwrap_or(change);
        let segs = monitor_and_split(&onsets, duration, offset, bpm_a, &config);
        let changed = segs
            .iter()
            .find(|s| (s.bpm - bpm_b).abs() < 1.5)
            .expect("missing 200");
        assert!(
            (changed.start_time - change).abs() < beat * 1.5,
            "change at {}, got {} segs={:?}",
            change,
            changed.start_time,
            segs.iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn staircase_recovers_200_then_210() {
        let config = AnalyzerConfig::default();
        let offset = 0.0;
        let b0 = 190.0;
        let b1 = 200.0;
        let b2 = 210.0;
        let bar0 = config.bar_seconds(b0);
        let t1 = offset + 8.0 * bar0;
        let t2 = t1 + 10.0 * (60.0 / b1);
        let t_end = t2 + 10.0 * (60.0 / b2);
        let mut onsets = grid_onsets(b0, offset, t1);
        onsets.extend(grid_onsets(b1, t1, t2));
        onsets.extend(grid_onsets(b2, t2, t_end));
        let segs = monitor_and_split(&onsets, t_end, offset, b0, &config);
        let bpms: Vec<f64> = segs.iter().map(|s| s.bpm).collect();
        assert!(
            bpms.iter().any(|b| (b - b1).abs() < 3.0),
            "missing 200 in {bpms:?}"
        );
        assert!(
            bpms.iter().any(|b| (b - b2).abs() < 3.0),
            "missing 210 in {bpms:?}"
        );
        let start_200 = segs
            .iter()
            .find(|s| (s.bpm - b1).abs() < 3.0)
            .unwrap()
            .start_time;
        assert!(
            (start_200 - t1).abs() < bar0 * 1.5,
            "200 at {start_200}, expected {t1} segs={:?}",
            segs.iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn long_off_grid_segment_peels_a_five_bpm_tail() {
        let config = AnalyzerConfig::default();
        let offset = 0.0;
        let b0 = 190.0;
        let b_long = 210.0;
        let b_tail = 215.0;
        let bar0 = config.bar_seconds(b0);
        let t1 = offset + 8.0 * bar0;
        let t_long = t1 + 16.0 * config.bar_seconds(b_long);
        let t_tail = t_long + 8.0 * (60.0 / b_tail);
        let t_end = t_tail + 8.0 * bar0;
        let mut onsets = grid_onsets(b0, offset, t1);
        onsets.extend(grid_onsets(b_long, t1, t_long));
        onsets.extend(grid_onsets(b_tail, t_long, t_tail));
        onsets.extend(grid_onsets(b0, t_tail, t_end));
        let segs = monitor_and_split(&onsets, t_end, offset, b0, &config);
        let got: Vec<(f64, f64)> = segs.iter().map(|s| (s.start_time, s.bpm)).collect();
        assert!(
            segs.iter().any(|s| (s.bpm - b_long).abs() < 3.0),
            "missing 210 in {got:?}"
        );
        let tail = segs.iter().find(|s| (s.bpm - b_tail).abs() < 4.0);
        assert!(tail.is_some(), "missing 215 tail in {got:?}");
        assert!(
            (tail.unwrap().start_time - t_long).abs() < config.bar_seconds(b_long) * 1.5,
            "215 at {}, expected {t_long} in {got:?}",
            tail.unwrap().start_time
        );
    }

    #[test]
    fn inserts_returning_excursion() {
        let config = AnalyzerConfig::default();
        let offset = 0.0;
        let b0 = 190.0;
        let b1 = 200.0;
        let bar0 = config.bar_seconds(b0);
        let t1 = offset + 8.0 * bar0;
        let t2 = t1 + 10.0 * (60.0 / b1);
        let t_end = t2 + 8.0 * bar0;
        let mut onsets = grid_onsets(b0, offset, t1);
        onsets.extend(grid_onsets(b1, t1, t2));
        onsets.extend(grid_onsets(b0, t2, t_end));
        let segs = monitor_and_split(&onsets, t_end, offset, b0, &config);
        let bump = segs.iter().find(|s| (s.bpm - b1).abs() < 3.0);
        assert!(
            bump.is_some(),
            "missing 200 excursion in {:?}",
            segs.iter()
                .map(|s| (s.start_time, s.bpm))
                .collect::<Vec<_>>()
        );
        let bump = bump.unwrap();
        assert!(
            (bump.start_time - t1).abs() < bar0 * 1.5,
            "200 at {}, expected {}",
            bump.start_time,
            t1
        );
    }

    #[test]
    fn one_bar_excursion_survives_a_quiet_gap() {
        let config = AnalyzerConfig::default();
        let offset = 0.0;
        let b0 = 190.0;
        let b1 = 200.0;
        let b2 = 210.0;
        let bar0 = config.bar_seconds(b0);
        let t1 = offset + 8.0 * bar0;
        let t2 = t1 + 10.0 * (60.0 / b1);
        let t3 = t2 + 10.0 * (60.0 / b2);
        let t_resume = t3 + 8.0;
        let t_end = t_resume + 8.0 * bar0;
        let mut onsets = grid_onsets(b0, offset, t1);
        onsets.extend(grid_onsets(b1, t1, t2));
        onsets.extend(grid_onsets(b2, t2, t3));
        onsets.extend(grid_onsets(b0, t_resume, t_end));
        let segs = monitor_and_split(&onsets, t_end, offset, b0, &config);
        let got: Vec<(f64, f64)> = segs.iter().map(|s| (s.start_time, s.bpm)).collect();
        assert!(
            segs.iter().any(|s| (s.bpm - b1).abs() < 4.0),
            "missing 200 in {got:?}"
        );
        assert!(
            segs.iter().any(|s| (s.bpm - b2).abs() < 5.0),
            "missing 210 in {got:?}"
        );
        let start_200 = segs
            .iter()
            .find(|s| (s.bpm - b1).abs() < 4.0)
            .unwrap()
            .start_time;
        assert!(
            (start_200 - t1).abs() < bar0 * 1.5,
            "200 at {start_200}, expected {t1} in {got:?}"
        );
    }

    #[test]
    fn short_staircase_survives_a_later_tempo() {
        // σκιά 81 s: a 200→210 bump of a couple of bars, then parent again,
        // then a long 210. Folding `[c2, t1)` after the bump returns 210, which
        // is not the insert hypothesis.
        let config = AnalyzerConfig::default();
        let offset = 0.0;
        let b0 = 190.0;
        let b1 = 200.0;
        let b2 = 210.0;
        let bar0 = config.bar_seconds(b0);
        let t1 = offset + 16.0 * bar0;
        let t2 = t1 + 10.0 * (60.0 / b1);
        let t3 = t2 + 10.0 * (60.0 / b2);
        let t4 = t3 + 8.0 * bar0;
        let t_end = t4 + 16.0 * config.bar_seconds(b2);
        let mut onsets = grid_onsets(b0, offset, t1);
        onsets.extend(grid_onsets(b1, t1, t2));
        onsets.extend(grid_onsets(b2, t2, t3));
        onsets.extend(grid_onsets(b0, t3, t4));
        onsets.extend(grid_onsets(b2, t4, t_end));
        let segs = monitor_and_split(&onsets, t_end, offset, b0, &config);
        let got: Vec<(f64, f64)> = segs.iter().map(|s| (s.start_time, s.bpm)).collect();
        let bump = segs.iter().find(|s| {
            s.start_time > t1 - bar0
                && s.start_time < t3 + bar0
                && ((s.bpm - b1).abs() < 8.0 || (s.bpm - b2).abs() < 8.0)
        });
        assert!(
            bump.is_some(),
            "missing 200/210 staircase around {t1} in {got:?}"
        );
        let bump = bump.unwrap();
        assert!(
            (bump.start_time - t1).abs() < bar0 * 1.5,
            "staircase at {}, expected {t1} in {got:?}",
            bump.start_time
        );
        assert!(
            segs.iter()
                .any(|s| (s.start_time - t4).abs() < bar0 * 2.0 && (s.bpm - b2).abs() < 5.0),
            "missing later 210 at {t4} in {got:?}"
        );
    }

    #[test]
    fn halftime_section_becomes_its_own_segment() {
        let config = AnalyzerConfig::default();
        let (bpm, offset) = (174.0, 0.1);
        let change = offset + 16.0 * config.bar_seconds(bpm);
        let end = change + 16.0 * config.bar_seconds(bpm);
        let mut onsets = grid_onsets(bpm, offset, change);
        onsets.extend(grid_onsets(bpm * 0.5, change, end));
        let one = vec![TempoSegment {
            start_time: offset,
            bpm,
            confidence: 1.0,
        }];
        let segs = split_halftime(&onsets, &one, end, &config);
        assert_eq!(segs.len(), 2, "{segs:?}");
        assert!((segs[1].bpm - 87.0).abs() < 1e-6, "{segs:?}");
        assert!(
            (segs[1].start_time - change).abs() < 60.0 / bpm,
            "boundary {} expected {change}",
            segs[1].start_time
        );
    }

    #[test]
    fn evenly_played_grid_is_not_halftime() {
        let config = AnalyzerConfig::default();
        let (bpm, offset) = (174.0, 0.1);
        let end = offset + 32.0 * config.bar_seconds(bpm);
        let onsets = grid_onsets(bpm, offset, end);
        let one = vec![TempoSegment {
            start_time: offset,
            bpm,
            confidence: 1.0,
        }];
        assert_eq!(split_halftime(&onsets, &one, end, &config).len(), 1);
    }

    #[test]
    fn sparse_hole_in_the_same_tempo_is_not_halftime() {
        let config = AnalyzerConfig::default();
        let (bpm, offset) = (174.0, 0.1);
        let bar = config.bar_seconds(bpm);
        let hole_start = offset + 16.0 * bar;
        let hole_end = hole_start + 6.0 * bar;
        let end = hole_end + 16.0 * bar;
        let mut onsets = grid_onsets(bpm, offset, hole_start);
        onsets.extend(grid_onsets(bpm * 0.5, hole_start, hole_end));
        onsets.extend(grid_onsets(bpm, hole_end, end));
        let one = vec![TempoSegment {
            start_time: offset,
            bpm,
            confidence: 1.0,
        }];
        let segs = split_halftime(&onsets, &one, end, &config);
        assert_eq!(segs.len(), 1, "sparse hole became {segs:?}");
    }

    #[test]
    fn prunes_unsupported_trailing_segment() {
        let config = AnalyzerConfig::default();
        let onsets = grid_onsets(150.0, 0.2, 20.0);
        let segs = vec![
            TempoSegment {
                start_time: 0.2,
                bpm: 150.0,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: 21.0,
                bpm: 256.0,
                confidence: 0.0,
            },
        ];
        // Even though the trailing silent sliver is > 4 beats at 256 BPM, it
        // has zero onsets and should be absorbed into the preceding segment.
        let out = super::prune_unsupported_segments(&onsets, segs, 23.0, &config);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].bpm, 150.0);
    }

    #[test]
    fn related_pulse_island_collapses_to_neighbors() {
        let config = AnalyzerConfig::default();
        let segs = vec![
            TempoSegment {
                start_time: 0.0,
                bpm: 190.0,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: 8.0,
                bpm: 127.9,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: 14.0,
                bpm: 190.2,
                confidence: 1.0,
            },
        ];
        let out = collapse_related_pulses(segs, 24.0, &config);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!((out[0].bpm - 190.0).abs() < 1.0, "{out:?}");
    }

    #[test]
    fn short_leading_half_collapses_into_the_double() {
        let config = AnalyzerConfig::default();
        let segs = vec![
            TempoSegment {
                start_time: 84.3,
                bpm: 94.3,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: 88.9,
                bpm: 190.2,
                confidence: 1.0,
            },
        ];
        let out = collapse_related_pulses(segs, 110.0, &config);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!((out[0].start_time - 84.3).abs() < 1e-9, "{out:?}");
        assert!((out[0].bpm - 190.2).abs() < 1e-9, "{out:?}");
    }

    #[test]
    fn long_halftime_section_before_a_double_stays() {
        let config = AnalyzerConfig::default();
        let bar_slow = config.bar_seconds(87.0);
        let change = 0.1 + 16.0 * bar_slow;
        let segs = vec![
            TempoSegment {
                start_time: 0.1,
                bpm: 87.0,
                confidence: 1.0,
            },
            TempoSegment {
                start_time: change,
                bpm: 174.0,
                confidence: 1.0,
            },
        ];
        let out = collapse_related_pulses(segs, change + 16.0 * config.bar_seconds(174.0), &config);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!((out[0].bpm - 87.0).abs() < 1e-9, "{out:?}");
    }
}
