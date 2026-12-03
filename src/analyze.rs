use crate::config::AnalyzerConfig;
use crate::drift::{
    constant_by_drift, drift_curve, drift_neighborhoods, drift_runs, segment_drift,
};
use crate::error::{Result, TimingError};
use crate::grid::{build_beats, estimate_confidence, grid_score, peak_ratio_confidence};
use crate::onset::{BassAttacks, OnsetEvidence};
use crate::tempo::{disambiguate_offset, score_bpm_local, score_global_tempo, snap_bpm_value};
use crate::tracker::{
    align_segment_grids, collapse_related_pulses, collapse_similar_segments, is_constant_tempo,
    map_from_monitor, merge_opening_double, merge_short_segments, onsets_in_range,
    peel_by_local_drift, prune_unsupported_segments, refine_acceleration, refine_change_points,
    refine_short_segments, refit_segments, sliding_windows, split_halftime, viterbi_path,
    DriftHints,
};
use crate::types::{
    Analysis, Onset, TempoCandidate, TempoMode, TempoSegment, TempoState, TempoWindow,
};

/// Onsets → global BPM → constant fast path, or window monitor + bar/beat split.
pub fn analyze_onsets(
    onsets: &[Onset],
    duration: f64,
    config: &AnalyzerConfig,
) -> Result<Analysis> {
    let mut analysis = analyze_with_evidence(onsets, duration, config, None)?;
    recheck_pulse(
        &mut analysis,
        config.hop_size as f64 / f64::from(config.target_sample_rate),
    );
    recover_edges(&mut analysis, config);
    Ok(analysis)
}

pub(crate) fn analyze_with_evidence(
    onsets: &[Onset],
    duration: f64,
    config: &AnalyzerConfig,
    evidence: Option<&OnsetEvidence>,
) -> Result<Analysis> {
    if !config.bpm_min.is_finite()
        || !config.bpm_max.is_finite()
        || config.bpm_min <= 0.0
        || config.bpm_max < config.bpm_min
    {
        return Err(TimingError::InvalidBpmRange {
            min: config.bpm_min,
            max: config.bpm_max,
        });
    }
    let bass = evidence.map(|evidence| &evidence.bass);
    if onsets.len() < 8 {
        return Err(TimingError::TooFewOnsets(onsets.len()));
    }
    let candidates = score_global_tempo(onsets, config);
    if candidates.is_empty() {
        return Err(TimingError::TooFewOnsets(onsets.len()));
    }
    let best = candidates[0].clone();
    let bar_sec = config.bar_seconds(best.bpm);

    // Phase-residual curve against the global grid. This, not a vote over
    // per-window BPM argmaxes, decides constant vs variable: it answers the
    // question charting actually asks — does one grid stay glued to the track?
    let ref_offset = disambiguate_offset(onsets, best.bpm, best.phase);
    let curve = drift_curve(onsets, best.bpm, ref_offset, duration, config);
    let flat = constant_by_drift(&curve, config);

    // The curve needs onsets to exist; on sparse input it yields too few
    // points to judge, and the old window vote is the only signal left.
    let mut stability = Vec::new();
    let constant = match flat {
        Some(_) => true,
        None if curve.points.len() < 6 => {
            stability = sliding_windows(
                onsets,
                duration,
                config.stability_window_bars * bar_sec,
                config.stability_hop_bars * bar_sec,
                config,
                Some(&best),
            );
            is_constant_tempo(&stability, best.bpm, config.bpm_stability_threshold)
        }
        None => false,
    };

    if constant {
        // The line slope refits the global BPM over the whole track, which is
        // finer than the folding grid can resolve on its own.
        let refined = flat.unwrap_or(best.bpm);
        return Ok(constant_analysis(
            onsets,
            duration,
            config,
            ConstantTrace {
                candidates,
                windows: stability,
                path: Vec::new(),
            },
            refined,
            bass,
        ));
    }

    let windows = sliding_windows(
        onsets,
        duration,
        config.local_window_bars * bar_sec,
        config.local_hop_bars * bar_sec,
        config,
        Some(&best),
    );
    let path = viterbi_path(&windows, config);

    // Slope breaks in the residual curve locate small changes that window
    // folding cannot see; the window monitor still catches big jumps, which
    // outrun the curve's phase unwrapping. Feed the splitter both.
    let drift_segments = segment_drift(&curve, config);
    let hoods = drift_neighborhoods(&drift_segments, config, best.bpm);
    let runs = drift_runs(&drift_segments, config);

    // The curve's runs come along as a BPM oracle, not as structure: it says
    // *what* tempo is playing far more precisely than folding a couple of bars
    // around a candidate boundary can, which is the only way a 150 → 152 step
    // survives the splitter's "is this actually a different tempo?" gate.
    let run_bpm: Vec<(f64, f64)> = runs.iter().map(|r| (r.start, r.bpm)).collect();
    let crossings: Vec<f64> = runs.iter().skip(1).map(|r| r.start).collect();

    // Anchor the grid on the first run, not on the whole track. `best.phase`
    // is folded globally, and on a variable track the reference grid slides
    // against the music at every change — so a global fold averages two or
    // more phases. When the accumulated slide lands near half a beat the
    // `φ` vs `φ + T/2` test is a coin toss (a short excursion and back is
    // exactly this: the tail is offset by whole beats plus a half). Losing it
    // displaces every parent bar line by half a beat, and the change point
    // then has no candidate to sit on, so the three-segment fit never beats
    // one BPM and the track is reported constant.
    let head = crossings
        .first()
        .map(|c| onsets_in_range(onsets, 0.0, *c))
        .unwrap_or(onsets);
    // Only the half-beat question is asked of the head. The folded phase itself
    // is fine — it is a global average and stays within a few ms of the head's
    // own — but `disambiguate_offset` is a two-way choice, so a tail sitting a
    // half-beat off flips it outright rather than pulling it slightly.
    let offset = if head.len() >= 8 {
        disambiguate_offset(head, best.bpm, best.phase)
    } else {
        disambiguate_offset(onsets, best.bpm, best.phase)
    };
    let mut segments = map_from_monitor(
        onsets,
        duration,
        offset,
        best.bpm,
        &windows,
        DriftHints {
            neighborhoods: &hoods,
            runs: &run_bpm,
        },
        config,
    );
    // Absorb pulse aliases while the splitter's boundaries still locate them.
    segments = collapse_related_pulses(segments, duration, config);

    // Only reconsider microsteps after the ordinary path returns one grid.
    // Verified slopes bypass the ordinary close-BPM merge on this return.
    let recover = |mut analysis: Analysis| {
        let [steady] = analysis.segments.as_slice() else {
            return analysis;
        };
        if flat.is_some() || curve.coverage() < config.drift_min_coverage {
            return analysis;
        }
        let Some(map) =
            crate::tracker::recover_microsteps(onsets, steady, &drift_segments, duration, config)
        else {
            return analysis;
        };
        analysis.offset = map[0].start_time;
        analysis.confidence = blend_confidence(&analysis.candidates, &map, duration);
        analysis.beats = build_beats(&map, duration, onsets);
        analysis.segments = map;
        analysis.mode = TempoMode::Variable;
        analysis
    };
    if segments.len() <= 1 {
        return Ok(recover(constant_analysis(
            onsets,
            duration,
            config,
            ConstantTrace {
                candidates,
                windows,
                path,
            },
            best.bpm,
            bass,
        )));
    }

    let first_end = segments[1].start_time;
    let first_onsets = onsets_in_range(onsets, 0.0, first_end.max(bar_sec));
    let anchor_onsets = if first_onsets.len() >= 8 {
        first_onsets
    } else {
        onsets
    };
    // `best.phase` belongs to the *global* grid, and on a variable track the
    // global BPM is usually some later segment's tempo — its phase is then not
    // an anchor for segment 0 at all. `disambiguate_offset` only tests φ and
    // φ + T/2, so it cannot walk a sixteenth-off phase back onto the beat.
    // Re-fit the phase at this segment's own BPM over its own onsets first.
    let local_phase =
        score_bpm_local(anchor_onsets, segments[0].bpm, config.half_beat_weight).phase;
    let offset = disambiguate_offset(anchor_onsets, segments[0].bpm, local_phase);
    segments[0].start_time = offset;
    refine_change_points(onsets, &mut segments, duration, &crossings, config);
    refit_segments(onsets, &mut segments, duration, config);
    refine_change_points(onsets, &mut segments, duration, &crossings, config);
    refit_segments(onsets, &mut segments, duration, config);
    // Re-read residual against a long off-grid segment's own BPM. Boundary
    // search after that is the wrong tool: it moves peeled 5 BPM steps until
    // they mix with the parent, then snap folds the mixture to an octave.
    segments = peel_by_local_drift(onsets, &segments, duration, best.bpm, config);

    // `min_segment_beats` was enforced on the raw split, but refinement moves
    // boundaries: when the monitor fired twice around one real change, both
    // boundaries slide onto it and leave a sub-beat sliver between them.
    // Absorb related-pulse islands *before* snap, so a 95 hole next to a 210
    // bump is not inside the window snap folds.
    let mut segments = cleanup_segments(segments, duration, config);
    refit_segments(onsets, &mut segments, duration, config);
    align_segment_grids(onsets, &mut segments, duration, config);
    refine_short_segments(onsets, &mut segments, duration, config);
    snap_segments(onsets, &mut segments, duration, config);
    segments = cleanup_segments(
        prune_unsupported_segments(onsets, segments, duration, config),
        duration,
        config,
    );
    // A single grid remains viable if the final tempo map offers no gain.
    let variable_score: f64 = segments
        .iter()
        .zip(
            segments
                .iter()
                .skip(1)
                .map(|s| s.start_time)
                .chain([duration]),
        )
        .map(|(seg, end)| {
            let local = onsets_in_range(onsets, seg.start_time, end);
            grid_score(local, seg.bpm, seg.start_time)
        })
        .sum();
    if variable_score <= grid_score(onsets, best.bpm, ref_offset) {
        let analysis = constant_analysis(
            onsets,
            duration,
            config,
            ConstantTrace {
                candidates,
                windows,
                path,
            },
            best.bpm,
            bass,
        );
        return Ok(if segments.len() == 1 {
            recover(analysis)
        } else {
            analysis
        });
    }
    if config.detect_halftime {
        segments = split_halftime(onsets, &segments, duration, config);
        segments = cleanup_segments(
            prune_unsupported_segments(onsets, segments, duration, config),
            duration,
            config,
        );
    }

    merge_opening_double(onsets, &mut segments, duration, config);
    let weak_tail = evidence.map_or(&[][..], |evidence| evidence.weak_tail.as_slice());
    refine_acceleration(onsets, weak_tail, &mut segments, duration, best.bpm, config);
    crate::tracker::refine_patterns(onsets, &mut segments, duration, config);
    let offset = segments
        .first()
        .map_or(offset, |segment| segment.start_time);
    let confidence = blend_confidence(&candidates, &segments, duration);
    let beats = build_beats(&segments, duration, onsets);
    let mode = if segments.len() > 1 {
        TempoMode::Variable
    } else {
        TempoMode::Constant
    };

    Ok(recover(Analysis {
        onsets: onsets.to_vec(),
        windows,
        path,
        beats,
        segments,
        candidates,
        offset,
        confidence,
        duration,
        mode,
        bar_seconds: bar_sec,
    }))
}

fn cleanup_segments(
    segments: Vec<TempoSegment>,
    duration: f64,
    config: &AnalyzerConfig,
) -> Vec<TempoSegment> {
    collapse_related_pulses(
        collapse_similar_segments(merge_short_segments(segments, duration, config), config),
        duration,
        config,
    )
}

struct ConstantTrace {
    candidates: Vec<TempoCandidate>,
    windows: Vec<TempoWindow>,
    path: Vec<TempoState>,
}

fn constant_analysis(
    onsets: &[Onset],
    duration: f64,
    config: &AnalyzerConfig,
    trace: ConstantTrace,
    bpm_hint: f64,
    bass: Option<&BassAttacks>,
) -> Analysis {
    let ConstantTrace {
        candidates,
        windows,
        path,
    } = trace;
    let best = &candidates[0];
    let bar_sec = config.bar_seconds(best.bpm);
    let bpm = snap_bpm_value(onsets, bpm_hint, config);
    let offset = disambiguate_offset(onsets, bpm, best.phase);
    let offset = bass.map_or(offset, |bass| {
        let window = config.stability_window_bars.max(1.0) * config.bar_seconds(bpm);
        bass.beat_phase(onsets, bpm, offset, window)
    });
    let confidence = constant_confidence(onsets, &candidates, bpm, offset);
    let segments = vec![TempoSegment {
        start_time: offset,
        bpm,
        confidence,
    }];
    // A halftime section is invisible to everything upstream — its onsets sit
    // on the grid we already have, so nothing looked wrong. See `split_halftime`.
    let segments = if config.detect_halftime {
        split_halftime(onsets, &segments, duration, config)
    } else {
        segments
    };
    let mode = if segments.len() > 1 {
        TempoMode::Variable
    } else {
        TempoMode::Constant
    };
    let beats = build_beats(&segments, duration, onsets);
    Analysis {
        onsets: onsets.to_vec(),
        windows,
        path,
        beats,
        segments,
        candidates,
        offset,
        confidence,
        duration,
        mode,
        bar_seconds: bar_sec,
    }
}

// The folding score includes a tempo prior. For a steady map, a different
// pulse among its finalists can explain both accents and subdivisions better.
pub(crate) fn recheck_pulse(analysis: &mut Analysis, sigma: f64) {
    use crate::grid::{clearly_better, window_scores};
    let [current] = analysis.segments.as_slice() else {
        if let Some(candidate) = analysis.candidates.first() {
            let steady = TempoSegment {
                start_time: candidate.phase,
                bpm: candidate.bpm,
                confidence: 0.0,
            };
            if prefers_single_grid(analysis, &steady, sigma) {
                set_single_grid(analysis, steady.bpm, steady.start_time);
            }
        }
        return;
    };
    for candidate in &analysis.candidates {
        let ratio = (candidate.bpm / current.bpm).log2();
        // Near-identical and octave-related grids already have dedicated fits.
        if (ratio - ratio.round()).abs() < 0.01 {
            continue;
        }
        let alternate = TempoSegment {
            start_time: candidate.phase,
            bpm: candidate.bpm,
            confidence: 0.0,
        };
        let period = 60.0 / (candidate.bpm * current.bpm).sqrt();
        let wins = [1.0, 2.0, 4.0].into_iter().all(|subdivision| {
            let scores = |segment| {
                window_scores(
                    &analysis.onsets,
                    std::slice::from_ref(segment),
                    period,
                    sigma,
                    subdivision,
                )
            };
            clearly_better(&scores(&alternate), &scores(current))
        });
        if wins {
            set_single_grid(analysis, alternate.bpm, alternate.start_time);
            break;
        }
    }
}

fn prefers_single_grid(analysis: &Analysis, steady: &TempoSegment, sigma: f64) -> bool {
    use crate::grid::{clearly_better, window_scores};
    let period = 60.0 / steady.bpm;
    let single = std::slice::from_ref(steady);
    let scores = |onsets: &[Onset], map: &[TempoSegment], subdivision| {
        window_scores(onsets, map, period, sigma, subdivision)
    };
    // Folding octaves onto a common period hides real half-time sections.
    // Compare a uniform grid only when the map also contains another tempo.
    if analysis.segments.iter().all(|s| {
        let octaves = (s.bpm / steady.bpm).log2();
        (s.bpm - steady.bpm * 2.0_f64.powf(octaves.round())).abs() <= 1.0
    }) {
        return false;
    }
    let gain = |new, old, subdivision| {
        clearly_better(
            &scores(&analysis.onsets, new, subdivision),
            &scores(&analysis.onsets, old, subdivision),
        )
    };
    if !gain(single, &analysis.segments, 1.0) || gain(&analysis.segments, single, 4.0) {
        return false;
    }
    // A quiet but independently supported plateau can be outweighed in the
    // whole-track score. Compare each local grid using only its own onsets.
    for (i, segment) in analysis.segments.iter().enumerate() {
        let end = analysis
            .segments
            .get(i + 1)
            .map_or(analysis.duration, |s| s.start_time);
        let local = onsets_in_range(&analysis.onsets, segment.start_time, end);
        if [1.0, 4.0].into_iter().all(|subdivision| {
            clearly_better(
                &scores(local, std::slice::from_ref(segment), subdivision),
                &scores(local, single, subdivision),
            )
        }) {
            return false;
        }
    }
    true
}

pub(crate) fn recover_edges(analysis: &mut Analysis, config: &AnalyzerConfig) {
    let [base] = analysis.segments.as_slice() else {
        return;
    };
    if let Some(segments) = crate::edges::recover(&analysis.onsets, base, config, analysis.duration)
    {
        analysis.offset = segments[0].start_time;
        analysis.confidence = blend_confidence(&analysis.candidates, &segments, analysis.duration);
        analysis.beats = build_beats(&segments, analysis.duration, &analysis.onsets);
        analysis.mode = TempoMode::Variable;
        analysis.segments = segments;
    }
}

pub(crate) fn set_single_grid(analysis: &mut Analysis, bpm: f64, offset: f64) {
    let confidence = constant_confidence(&analysis.onsets, &analysis.candidates, bpm, offset);
    analysis.segments.truncate(1);
    analysis.mode = TempoMode::Constant;
    analysis.segments[0] = TempoSegment {
        start_time: offset,
        bpm,
        confidence,
    };
    analysis.offset = offset;
    analysis.confidence = confidence;
    analysis.beats = build_beats(&analysis.segments, analysis.duration, &analysis.onsets);
}

fn constant_confidence(
    onsets: &[Onset],
    candidates: &[crate::types::TempoCandidate],
    bpm: f64,
    offset: f64,
) -> f32 {
    0.55 * peak_ratio_confidence(candidates) + 0.45 * estimate_confidence(onsets, bpm, offset)
}

fn snap_segments(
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
        segments[i].bpm = snap_bpm_value(local, segments[i].bpm, config);
        segments[i].confidence = estimate_confidence(local, segments[i].bpm, start);
    }
}

fn blend_confidence(
    candidates: &[crate::types::TempoCandidate],
    segments: &[TempoSegment],
    duration: f64,
) -> f32 {
    let peak = peak_ratio_confidence(candidates);
    let mut acc = 0.0f32;
    let mut wsum = 0.0f32;
    for (i, seg) in segments.iter().enumerate() {
        let end = segments
            .get(i + 1)
            .map(|s| s.start_time)
            .unwrap_or(duration);
        let w = (end - seg.start_time).max(0.0) as f32;
        acc += seg.confidence * w;
        wsum += w;
    }
    let grid = if wsum > 0.0 { acc / wsum } else { 0.0 };
    (0.45 * peak + 0.55 * grid).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::analyze_onsets;
    use crate::config::AnalyzerConfig;
    use crate::types::{Onset, TempoMode};

    #[test]
    fn steady_pulse_recheck_updates_the_export_and_each_beat() {
        let config = AnalyzerConfig::default();
        let offset = 0.043;
        let onsets: Vec<_> = (0..180)
            .map(|i| Onset {
                time: offset + f64::from(i) * 60.0 / 260.0,
                strength: 1.0,
            })
            .collect();
        let mut analysis = analyze_onsets(&onsets, 42.0, &config).unwrap();
        let candidate = |bpm, score| crate::TempoCandidate {
            bpm,
            phase: offset,
            score,
        };
        analysis.candidates = vec![candidate(260.0 * 2.0 / 3.0, 1.0), candidate(260.0, 0.9)];
        super::set_single_grid(&mut analysis, 260.0 * 2.0 / 3.0, offset);
        super::recheck_pulse(&mut analysis, 0.012);
        let map = analysis.timing_map();
        assert_eq!(map.tempo.len(), 1);
        assert_eq!(map.tempo[0].bpm, 260.0);
        assert_eq!(map.offset, map.tempo[0].time);
        assert_eq!(map.offset, analysis.beats[0].time);
        for (beat, onset) in analysis.beats.iter().zip(&onsets) {
            assert!((beat.time - onset.time).abs() < 1e-9);
            assert_eq!(beat.confidence, map.confidence);
        }
    }

    #[test]
    fn rejects_invalid_bpm_range() {
        let onsets: Vec<Onset> = (0..16)
            .map(|i| Onset {
                time: 0.1 + i as f64 * 0.5,
                strength: 1.0,
            })
            .collect();
        for (min, max) in [
            (0.0, 120.0),
            (-10.0, 120.0),
            (200.0, 100.0),
            (f64::NAN, 200.0),
        ] {
            let config = AnalyzerConfig {
                bpm_min: min,
                bpm_max: max,
                ..AnalyzerConfig::default()
            };
            assert!(matches!(
                analyze_onsets(&onsets, 10.0, &config),
                Err(crate::TimingError::InvalidBpmRange { .. })
            ));
        }
    }

    #[test]
    fn builds_single_segment_map() {
        let period = 0.5;
        let onsets: Vec<Onset> = (0..32)
            .map(|i| Onset {
                time: 0.1 + i as f64 * period,
                strength: 0.9,
            })
            .collect();
        let analysis = analyze_onsets(&onsets, 16.0, &AnalyzerConfig::default()).unwrap();
        assert_eq!(analysis.segments.len(), 1);
        assert_eq!(analysis.mode, TempoMode::Constant);
        assert!((analysis.segments[0].bpm - 120.0).abs() < 0.05);
        assert!((analysis.offset - 0.1).abs() < 0.02);
        assert!(analysis.confidence > 0.4);
    }
}
