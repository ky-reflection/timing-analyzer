use std::path::Path;

use serde::Deserialize;
use timing_analyzer::{analyze_file, Analysis, AnalyzerConfig, TempoMode};

#[derive(Deserialize)]
struct ExpectedChart {
    tempo: Vec<ExpectedTempo>,
    comparison_end: Option<f64>,
}

#[derive(Deserialize)]
struct ExpectedTempo {
    time: f64,
    bpm: f64,
}

fn fixtures() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
}

fn beat_hits(
    analysis: &Analysis,
    segment: &ExpectedTempo,
    end: f64,
    boundary_slop: f64,
) -> (usize, usize) {
    let mut hits = 0;
    let mut beats = 0;
    let period = 60.0 / segment.bpm;
    let mut time = segment.time;
    while time < end - boundary_slop {
        let first = analysis
            .beats
            .partition_point(|beat| beat.time < time - 0.025);
        if analysis
            .beats
            .get(first)
            .is_some_and(|beat| beat.time <= time + 0.025)
        {
            hits += 1;
        }
        beats += 1;
        time += period;
    }
    (hits, beats)
}

#[test]
#[ignore = "requires the local Skia audio fixture"]
fn skia_recovers_each_tempo_step_before_the_ritardando() {
    let config = AnalyzerConfig::default();
    let analysis = analyze_file(&fixtures().join("skia/audio.wav"), &config).unwrap();
    let expected: ExpectedChart =
        serde_json::from_str(include_str!("fixtures/skia/expected.json")).unwrap();
    assert_eq!(analysis.mode, TempoMode::Variable);

    // The chart ends with sub-bar tempo changes outside V1's minimum span.
    let spans = expected.tempo.windows(2).take_while(|pair| {
        (pair[1].time - pair[0].time) * pair[0].bpm / 60.0 >= config.min_segment_beats
    });
    assert_eq!(analysis.segments.len(), spans.clone().count());

    let mut hits = 0;
    let mut beats = 0;
    for (pair, actual) in spans.zip(&analysis.segments) {
        let (segment, next) = (&pair[0], &pair[1]);
        let time_error = actual.start_time - segment.time;
        let bpm_error = actual.bpm - segment.bpm;
        assert!(
            time_error.abs() < 0.025 && bpm_error.abs() < 1.0,
            "{:.3}s / {:.2} BPM: timing error {time_error:+.3}s, BPM error {bpm_error:+.2}",
            segment.time,
            segment.bpm,
        );
        let (segment_hits, segment_beats) = beat_hits(&analysis, segment, next.time, 1e-6);
        hits += segment_hits;
        beats += segment_beats;
    }
    assert!(
        hits as f64 / beats as f64 > 0.95,
        "{hits}/{beats} beats within 25 ms"
    );
}

#[test]
#[ignore = "requires the local Aleph-0 audio fixture"]
fn aleph0_recovers_the_grid_after_acceleration() {
    let config = AnalyzerConfig {
        bpm_min: 35.0,
        bpm_max: 400.0,
        ..AnalyzerConfig::default()
    };
    let analysis = analyze_file(&fixtures().join("aleph0/audio.mp3"), &config).unwrap();
    let expected: ExpectedChart =
        serde_json::from_str(include_str!("fixtures/aleph0/expected.json")).unwrap();
    let end = expected.comparison_end.unwrap();
    let plateau = expected.tempo.last().unwrap();
    assert_eq!(analysis.mode, TempoMode::Variable);
    assert!(end <= analysis.duration);

    // The osu! timing points are rounded to milliseconds.
    let (plateau_hits, plateau_beats) = beat_hits(&analysis, plateau, end, 0.001);
    let (hits, beats) = expected
        .tempo
        .windows(2)
        .map(|pair| beat_hits(&analysis, &pair[0], pair[1].time, 0.001))
        .fold((plateau_hits, plateau_beats), |(h, n), (more_h, more_n)| {
            (h + more_h, n + more_n)
        });
    println!("Aleph-0 full reference: {hits}/{beats} beats within 25 ms");
    println!("Aleph-0 post-acceleration: {plateau_hits}/{plateau_beats} beats within 25 ms");
    assert!(hits as f64 / beats as f64 > 0.86);
    assert!(plateau_hits as f64 / plateau_beats as f64 > 0.95);

    let midpoint = (plateau.time + end) * 0.5;
    let stable_tempo = analysis
        .segments
        .iter()
        .rev()
        .find(|seg| seg.start_time <= midpoint)
        .unwrap();
    assert!((stable_tempo.bpm - plateau.bpm).abs() < 1.0);
    assert!(
        (stable_tempo.start_time - plateau.time).abs() < 0.025,
        "250 BPM resumes at {:.3}s, reference {:.3}s",
        stable_tempo.start_time,
        plateau.time,
    );
}

#[test]
#[ignore = "requires the local Shirohitorisama and alive audio fixtures"]
fn constant_audio_keeps_its_chart_tempo() {
    let config = AnalyzerConfig::default();
    for (fixture, bpm) in [
        ("shirohitorisama/audio.ogg", 220.0),
        ("alive/audio.ogg", 130.0),
    ] {
        let analysis = analyze_file(&fixtures().join(fixture), &config).unwrap();
        assert_eq!(analysis.mode, TempoMode::Constant, "{fixture}");
        assert_eq!(analysis.segments.len(), 1, "{fixture}");
        assert!((analysis.segments[0].bpm - bpm).abs() < 0.05, "{fixture}");
        let grid = ExpectedTempo { time: 0.0, bpm };
        let (hits, total) = beat_hits(&analysis, &grid, analysis.duration - 1.0, 1e-6);
        assert!(
            hits as f64 / total as f64 >= 0.99,
            "{fixture}: {hits}/{total} beats within 25 ms"
        );
    }
}
