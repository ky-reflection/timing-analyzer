use std::{
    collections::HashSet,
    error::Error,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};
use timing_analyzer::auto_range::{analyze_file_auto_range, RangeTrial};
use timing_analyzer::{analyze_file, load_mono, AnalyzerConfig};

const BEAT_TOLERANCE: f64 = 0.025;
const BPM_TOLERANCE: f64 = 1.0;
const BPM_PASS_COVERAGE: f64 = 0.99;
const BEAT_PASS_FRACTION: f64 = 0.95;
// osu! timing points are rounded to milliseconds. Avoid counting a beat twice
// when the computed beat just precedes the next timing point.
const GRID_ROUNDING: f64 = 0.0011;

#[derive(Parser)]
#[command(about = "Compare the analyzer against chart timing for real audio")]
struct Args {
    /// Case index. Reference paths in the index are project-relative or absolute.
    #[arg(long, default_value = "benchmark/cases.json")]
    catalog: PathBuf,
    /// Case IDs. With no IDs, run every selected case in the catalog.
    cases: Vec<String>,
    /// Run one group from the catalog.
    #[arg(long, value_enum, conflicts_with = "cases")]
    group: Option<Group>,
    /// Choose the original 43 or the 57 added in the 100-song expansion.
    #[arg(long, value_enum, conflicts_with = "cases")]
    cohort: Option<Cohort>,
    /// Analyze this many groups of songs concurrently. Report order is unchanged.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..))]
    jobs: u16,
    /// Print the comparison for each reference segment.
    #[arg(long)]
    details: bool,
    /// Print the compact columns used by the historical baselines.
    #[arg(long)]
    legacy: bool,
    #[arg(long, default_value_t = 60.0)]
    bpm_min: f64,
    #[arg(long, default_value_t = 400.0)]
    bpm_max: f64,
    /// Select a search range from the onset evidence for each song.
    #[arg(long, conflicts_with_all = ["bpm_min", "bpm_max", "legacy"])]
    auto_range: bool,
    /// Trim exact leading digital silence before fitting the beat grid.
    #[arg(long)]
    trim_leading_silence: bool,
    /// Score external <case-id>.json timing maps instead of running the analyzer.
    #[arg(long, conflicts_with_all = ["auto_range", "legacy", "bpm_min", "bpm_max"])]
    candidate_dir: Option<PathBuf>,
    /// Save the analyzed tempo map and exact beat times for experiment replay.
    #[arg(long, conflicts_with = "candidate_dir")]
    write_predictions: Option<PathBuf>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum Group {
    Constant,
    Variable,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum Cohort {
    #[default]
    Original,
    Expansion,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    group: Group,
    reference: String,
    comparison_end: Option<f64>,
    #[serde(default)]
    cohort: Cohort,
}

#[derive(Deserialize)]
struct Reference {
    files: Files,
    tempo: Vec<Event>,
    comparison_end: Option<f64>,
    /// Explicit quarter-note times for formats with tempo changes between beats.
    beats: Option<Vec<f64>>,
}

#[derive(Deserialize)]
struct Files {
    audio: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Event {
    time: f64,
    bpm: f64,
}

#[derive(Deserialize, Serialize)]
struct CandidateMap {
    tempo: Vec<Event>,
    beats: Option<Vec<f64>>,
}

struct Cut {
    time: f64,
    before: f64,
    after: f64,
}

struct Matches {
    hits: usize,
    reference: usize,
    output: usize,
}

impl Matches {
    fn extra(&self) -> usize {
        self.output - self.hits
    }

    fn recall(&self) -> f64 {
        self.hits as f64 / self.reference.max(1) as f64
    }

    fn precision(&self) -> f64 {
        self.hits as f64 / self.output.max(1) as f64
    }

    fn f1(&self) -> f64 {
        let total = self.reference + self.output;
        if total == 0 {
            return 1.0;
        }
        2.0 * self.hits as f64 / total as f64
    }
}

struct CaseScore {
    bpm_mae: f64,
    bpm_coverage: f64,
    cuts: Matches,
    beats: Matches,
    range: Option<RangeTrial>,
}

impl CaseScore {
    fn out_of_100(&self) -> f64 {
        (self.bpm_coverage + self.cuts.f1() + self.beats.f1()) * (100.0 / 3.0)
    }

    fn checks(&self) -> [bool; 3] {
        [
            self.bpm_coverage >= BPM_PASS_COVERAGE,
            self.cuts.hits == self.cuts.reference && self.cuts.extra() == 0,
            self.beats.recall() >= BEAT_PASS_FRACTION
                && self.beats.precision() >= BEAT_PASS_FRACTION,
        ]
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    if !(args.bpm_min.is_finite()
        && args.bpm_max.is_finite()
        && args.bpm_min > 0.0
        && args.bpm_max > args.bpm_min)
    {
        return Err("expected a finite, positive BPM range with min < max".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let catalog: Vec<Case> = serde_json::from_slice(&fs::read(root.join(&args.catalog))?)?;
    let cases = if args.cases.is_empty() {
        catalog
            .iter()
            .filter(|case| {
                args.group.is_none_or(|group| group == case.group)
                    && args.cohort.is_none_or(|cohort| cohort == case.cohort)
            })
            .collect::<Vec<_>>()
    } else {
        args.cases
            .iter()
            .map(|id| {
                catalog
                    .iter()
                    .find(|case| &case.id == id)
                    .ok_or_else(|| format!("unknown case {id:?} in {}", args.catalog.display()))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    let config = AnalyzerConfig {
        bpm_min: args.bpm_min,
        bpm_max: args.bpm_max,
        trim_leading_silence: args.trim_leading_silence,
        ..AnalyzerConfig::default()
    };
    if let Some(dir) = &args.write_predictions {
        let ids: HashSet<_> = cases.iter().map(|case| &case.id).collect();
        if ids.len() != cases.len() {
            return Err("expected unique case IDs when writing predictions".into());
        }
        fs::create_dir_all(dir)?;
    }
    let mut failures = 0;
    let mut results = Vec::with_capacity(cases.len());
    let run = |case: &&Case| run_case(root, case, &config, &args).map_err(|err| err.to_string());
    let jobs = usize::from(args.jobs).min(cases.len());
    let measured: Vec<_> = if jobs <= 1 {
        cases.iter().map(run).collect()
    } else {
        std::thread::scope(|scope| {
            let batches: Vec<_> = cases
                .chunks(cases.len().div_ceil(jobs))
                .map(|batch| scope.spawn(move || batch.iter().map(run).collect::<Vec<_>>()))
                .collect();
            batches
                .into_iter()
                .flat_map(|batch| batch.join().expect("benchmark worker panicked"))
                .collect()
        })
    };
    for (case, outcome) in cases.into_iter().zip(measured) {
        match outcome {
            Ok((score, details)) => results.push((case, score, details)),
            Err(error) => {
                eprintln!("{}: {error}", case.id);
                failures += 1;
            }
        }
    }
    if args.legacy {
        print_legacy(&results, &config);
    } else {
        print_report(&results, &config, &args);
    }
    if failures > 0 {
        return Err(format!("{failures} benchmark case(s) could not be evaluated").into());
    }
    Ok(())
}

fn print_report(results: &[(&Case, CaseScore, String)], config: &AnalyzerConfig, args: &Args) {
    let bpm_min = config.bpm_min;
    let bpm_max = config.bpm_max;
    if args.candidate_dir.is_some() {
        println!("External timing maps | integer multiples equivalent");
    } else if args.auto_range {
        println!("Automatic BPM range per song | integer multiples equivalent");
    } else {
        println!("Search {bpm_min}–{bpm_max} BPM | integer multiples equivalent");
    }
    println!(
        "Passing a song requires BPM within ±{BPM_TOLERANCE} for at least {:.0}% of scored time, all cuts hit with 0 extras, and at least {:.0}% of both beat grids matched.",
        100.0 * BPM_PASS_COVERAGE,
        100.0 * BEAT_PASS_FRACTION,
    );
    println!(
        "Cuts and beats must be within ±{} ms. Both BPMs of a cut must also be within ±{BPM_TOLERANCE}.",
        BEAT_TOLERANCE * 1000.0,
    );
    println!("Score /100 is the mean of BPM time coverage, cut F1 and beat F1, as percentages.");
    println!(
        "\n{:<10} {:>10} {:>12} {:>12} {:>12} {:>12}",
        "Group", "Mean /100", "Songs passed", "BPM passed", "Cuts passed", "Beats passed"
    );
    for (label, group) in [
        ("All", None),
        ("Constant", Some(Group::Constant)),
        ("Variable", Some(Group::Variable)),
    ] {
        let (mut total, mut passed, mut checks_passed) = (0, 0, [0; 3]);
        let mut score_sum = 0.0;
        for (_, score, _) in results
            .iter()
            .filter(|(case, _, _)| group.is_none_or(|group| group == case.group))
        {
            total += 1;
            score_sum += score.out_of_100();
            let checks = score.checks();
            passed += usize::from(checks.iter().all(|&check| check));
            for (count, check) in checks_passed.iter_mut().zip(checks) {
                *count += usize::from(check);
            }
        }
        if total > 0 {
            let [bpm, cuts, beats] = checks_passed.map(|count| format!("{count}/{total}"));
            println!(
                "{label:<10} {:10.1} {:>12} {bpm:>12} {cuts:>12} {beats:>12}",
                score_sum / total as f64,
                format!("{passed}/{total}")
            );
        }
    }

    let cut_hits: usize = results.iter().map(|(_, score, _)| score.cuts.hits).sum();
    let cut_total: usize = results
        .iter()
        .map(|(_, score, _)| score.cuts.reference)
        .sum();
    let extra_cuts: usize = results.iter().map(|(_, score, _)| score.cuts.extra()).sum();
    if cut_total > 0 || extra_cuts > 0 {
        println!("\nTempo cuts across scored songs   {cut_hits}/{cut_total} hit, {} missed, {extra_cuts} extra", cut_total - cut_hits);
    }
    println!("\nResult lists the checks that failed. A dash under Cuts hit means the chart has no scored tempo changes.");
    let range_header = if args.auto_range { "   BPM search" } else { "" };
    println!(
        "{:<19} {:>10} {:<16} {:>11} {:>9} {:>10} {:>18} {:>22}{range_header}",
        "Song",
        "Score /100",
        "Result",
        "BPM correct",
        "Cuts hit",
        "Extra cuts",
        "Beats hit",
        "Unmatched output beats"
    );
    for (case, score, details) in results {
        let failed = ["BPM", "CUTS", "BEATS"]
            .into_iter()
            .zip(score.checks())
            .filter_map(|(label, passed)| (!passed).then_some(label))
            .collect::<Vec<_>>()
            .join(", ");
        let result = if failed.is_empty() { "PASS" } else { &failed };
        let cut_hits = if score.cuts.reference == 0 {
            "-".to_string()
        } else {
            format!("{}/{}", score.cuts.hits, score.cuts.reference)
        };
        let beat_hits = format!(
            "{}/{} ({:.1}%)",
            score.beats.hits,
            score.beats.reference,
            100.0 * score.beats.recall()
        );
        let range = score.range.map_or_else(String::new, |trial| {
            format!("   {}–{}", trial.bpm_min, trial.bpm_max)
        });
        println!(
            "{:<19} {:10.1} {result:<16} {:10.1}% {cut_hits:>9} {:10} {beat_hits:>18} {:22}{range}",
            case.id,
            score.out_of_100(),
            100.0 * score.bpm_coverage,
            score.cuts.extra(),
            score.beats.extra()
        );
        if !details.is_empty() {
            println!("{details}");
        }
    }
}

fn print_legacy(results: &[(&Case, CaseScore, String)], config: &AnalyzerConfig) {
    println!(
        "Search {:.0}–{:.0} BPM | integer multiples equivalent | cut ±25 ms and ±1 BPM | beat ±25 ms",
        config.bpm_min, config.bpm_max
    );
    println!(
        "{:<19} {:>8} {:>8} {:>11} {:>11} {:>11}",
        "Case", "BPM MAE", "BPM ≤1", "Cut hit/ref", "Cut hit/out", "Beat P / R"
    );
    for (case, score, details) in results {
        let cuts = &score.cuts;
        println!(
            "{:<19} {:8.2} {:7.1}% {:>11} {:>11} {:5.1}/{:<5.1}",
            case.id,
            score.bpm_mae,
            100.0 * score.bpm_coverage,
            format!("{}/{}", cuts.hits, cuts.reference),
            format!("{}/{}", cuts.hits, cuts.output),
            100.0 * score.beats.precision(),
            100.0 * score.beats.recall(),
        );
        print!("{details}");
    }
}

fn run_case(
    root: &Path,
    case: &Case,
    config: &AnalyzerConfig,
    args: &Args,
) -> Result<(CaseScore, String), Box<dyn Error>> {
    let path = root.join(&case.reference);
    let reference: Reference = serde_json::from_slice(&fs::read(&path)?)?;
    let expected = &reference.tempo;
    if !valid_tempo(expected) {
        return Err("reference needs positive BPM and increasing event times".into());
    }
    let audio = path.with_file_name(&reference.files.audio);
    let (duration, actual, output_beats, range) = if let Some(dir) = &args.candidate_dir {
        let path = dir.join(format!("{}.json", case.id));
        let candidate: CandidateMap = serde_json::from_slice(&fs::read(path)?)?;
        if !valid_tempo(&candidate.tempo) {
            return Err("candidate needs positive BPM and increasing event times".into());
        }
        let duration = load_mono(&audio, config.target_sample_rate)?.duration();
        let beats = candidate
            .beats
            .unwrap_or_else(|| beat_grid(&candidate.tempo, duration));
        (duration, candidate.tempo, beats, None)
    } else {
        let (analysis, range) = if args.auto_range {
            let result = analyze_file_auto_range(&audio, config)?;
            (result.analysis, Some(result.trials[result.selected]))
        } else {
            (analyze_file(&audio, config)?, None)
        };
        let tempo = analysis
            .segments
            .iter()
            .map(|segment| Event {
                time: segment.start_time,
                bpm: segment.bpm,
            })
            .collect::<Vec<_>>();
        let beats = analysis
            .beats
            .iter()
            .map(|beat| beat.time)
            .collect::<Vec<_>>();
        (analysis.duration, tempo, beats, range)
    };
    let start = expected[0].time.max(0.0);
    let end = case
        .comparison_end
        .or(reference.comparison_end)
        .unwrap_or(duration);
    if !end.is_finite() || start >= end || end > duration + GRID_ROUNDING {
        return Err(format!(
            "invalid evaluation interval {start:.3}..{end:.3} for {:.3}s audio",
            duration
        )
        .into());
    }
    if actual.is_empty() {
        return Err("analyzer returned no tempo segments".into());
    }
    let (bpm_mae, bpm_coverage) = tempo_scores(expected, &actual, start, end);

    let expected_cuts = cuts(expected, start, end, 0.01);
    let actual_cuts = cuts(&actual, start, end, BPM_TOLERANCE);
    let cut_pairs = cut_matches(&expected_cuts, &actual_cuts);

    let reference_beats = reference.beats.unwrap_or_else(|| beat_grid(expected, end));
    if reference_beats.iter().any(|t| !t.is_finite())
        || reference_beats.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("reference beat times must be strictly increasing".into());
    }
    if output_beats.iter().any(|t| !t.is_finite())
        || output_beats.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("output beat times must be strictly increasing".into());
    }
    let (beat_hits, beat_actual, beat_expected) = score_beats(
        &reference_beats,
        &output_beats,
        expected,
        &actual,
        start,
        end,
    );

    let score = CaseScore {
        bpm_mae,
        bpm_coverage,
        cuts: Matches {
            hits: cut_pairs.iter().flatten().count(),
            reference: expected_cuts.len(),
            output: actual_cuts.len(),
        },
        beats: Matches {
            hits: beat_hits,
            reference: beat_expected,
            output: beat_actual,
        },
        range,
    };

    let mut report = String::new();
    if args.details {
        let off_tempo = (end - start) * (1.0 - score.bpm_coverage).max(0.0);
        writeln!(
            report,
            "  {start:.3}–{end:.3} s | {off_tempo:.2} s off tempo | {:.2} BPM mean error | {} missed beats | {:.1}% of output beats matched",
            score.bpm_mae,
            beat_expected - beat_hits,
            100.0 * score.beats.precision(),
        )?;
        writeln!(
            report,
            "  {:>8}–{:<8} s  {:>10}  {:>13}  {:>11}   Cut at start",
            "From", "To", "Chart BPM", "Midpoint BPM", "BPM correct"
        )?;
        for (i, event) in expected
            .iter()
            .enumerate()
            .take_while(|(_, event)| event.time < end)
        {
            let left = event.time.max(start);
            let right = expected.get(i + 1).map_or(end, |next| end.min(next.time));
            if left >= right {
                continue;
            }
            let at_mid = actual[bpm_index(&actual, (left + right) * 0.5)].bpm;
            let (_, coverage) = tempo_scores(expected, &actual, left, right);
            let cut = expected_cuts
                .iter()
                .zip(&cut_pairs)
                .find(|(cut, _)| cut.time == left)
                .map_or_else(
                    || "-".into(),
                    |(reference_cut, matched)| {
                        if let Some(j) = *matched {
                            return format!("HIT {:+.1} ms", 1000.0 * (actual_cuts[j].time - left));
                        }
                        let nearby = 4.0 * 60.0 / reference_cut.before.min(reference_cut.after);
                        let nearest = actual_cuts
                            .iter()
                            .filter(|cut| {
                                (cut.time - left).abs() <= nearby
                                    && same_cut_tempo(reference_cut, cut)
                            })
                            .min_by(|a, b| (a.time - left).abs().total_cmp(&(b.time - left).abs()));
                        match nearest {
                            None => "MISS (no nearby change with matching BPMs)".into(),
                            Some(cut) if (cut.time - left).abs() <= BEAT_TOLERANCE => {
                                "MISS (nearby change could not be paired in order)".into()
                            }
                            Some(cut) => format!(
                                "MISS (nearest matching BPM change {:+.1} ms)",
                                1000.0 * (cut.time - left)
                            ),
                        }
                    },
                );
            writeln!(
                report,
                "  {left:8.3}–{right:8.3} s  {:10.3}  {at_mid:13.3}  {:10.1}%   {cut}",
                event.bpm,
                100.0 * coverage
            )?;
        }
        if score.cuts.extra() > 0 {
            writeln!(report, "  Extra output cuts (time, before → after)")?;
            for (j, cut) in actual_cuts.iter().enumerate() {
                if !cut_pairs.contains(&Some(j)) {
                    writeln!(
                        report,
                        "    {:.3} s   {:.3} → {:.3} BPM",
                        cut.time, cut.before, cut.after
                    )?;
                }
            }
        }
    }
    if let Some(dir) = &args.write_predictions {
        let path = dir.join(format!("{}.json", case.id));
        let map = CandidateMap {
            tempo: actual,
            beats: Some(output_beats),
        };
        fs::write(path, serde_json::to_vec(&map)?)?;
    }
    Ok((score, report))
}

fn valid_tempo(events: &[Event]) -> bool {
    !events.is_empty()
        && events
            .iter()
            .all(|event| event.time.is_finite() && event.bpm.is_finite() && event.bpm > 0.0)
        && events.windows(2).all(|pair| pair[0].time < pair[1].time)
}

fn bpm_index(events: &[Event], time: f64) -> usize {
    events
        .partition_point(|event| event.time <= time)
        .saturating_sub(1)
}

fn tempo_intervals<'a>(
    expected: &'a [Event],
    actual: &'a [Event],
    start: f64,
    end: f64,
) -> impl Iterator<Item = (f64, f64, f64, f64)> + 'a {
    let (mut r, mut a) = (bpm_index(expected, start), bpm_index(actual, start));
    let mut time = start;
    std::iter::from_fn(move || {
        if time >= end {
            return None;
        }
        let next_ref = expected.get(r + 1).map_or(end, |event| event.time);
        let next_actual = actual.get(a + 1).map_or(end, |event| event.time);
        let next = next_ref.min(next_actual).min(end);
        let span = (time, next, expected[r].bpm, actual[a].bpm);
        if next == next_ref {
            r += 1;
        }
        if next == next_actual {
            a += 1;
        }
        time = next;
        Some(span)
    })
}

fn bpm_error(reference: f64, actual: f64) -> (f64, usize) {
    let slow = reference.min(actual);
    let fast = reference.max(actual);
    let ratio = (fast / slow).round();
    ((fast - slow * ratio).abs(), ratio as usize)
}

fn tempo_scores(expected: &[Event], actual: &[Event], start: f64, end: f64) -> (f64, f64) {
    let mut error = 0.0;
    let mut within = 0.0;
    for (left, right, reference, measured) in tempo_intervals(expected, actual, start, end) {
        let (delta, _) = bpm_error(reference, measured);
        error += (right - left) * delta;
        if delta <= BPM_TOLERANCE {
            within += right - left;
        }
    }
    (error / (end - start), within / (end - start))
}

fn cuts(events: &[Event], start: f64, end: f64, harmonic_tolerance: f64) -> Vec<Cut> {
    events
        .windows(2)
        .filter_map(|pair| {
            let (before, after) = (pair[0].bpm, pair[1].bpm);
            let (error, factor) = bpm_error(before.min(after), before.max(after));
            let changes_pulse =
                (before - after).abs() > 1e-6 && (factor == 1 || error > harmonic_tolerance);
            let time = pair[1].time;
            (time > start && time < end && changes_pulse).then_some(Cut {
                time,
                before,
                after,
            })
        })
        .collect()
}

fn same_cut_tempo(reference: &Cut, actual: &Cut) -> bool {
    bpm_error(reference.before, actual.before).0 <= BPM_TOLERANCE
        && bpm_error(reference.after, actual.after).0 <= BPM_TOLERANCE
}

fn cut_matches(expected: &[Cut], actual: &[Cut]) -> Vec<Option<usize>> {
    // Maximize chronological pairs, then minimize their total time error.
    let mut scores = vec![vec![(0, 0.0); actual.len() + 1]; expected.len() + 1];
    for (i, reference) in expected.iter().enumerate() {
        for (j, candidate) in actual.iter().enumerate() {
            let (skip_reference, skip_output) = (scores[i][j + 1], scores[i + 1][j]);
            let mut best = if skip_reference > skip_output {
                skip_reference
            } else {
                skip_output
            };
            let delta = (reference.time - candidate.time).abs();
            if delta <= BEAT_TOLERANCE && same_cut_tempo(reference, candidate) {
                let (hits, error) = scores[i][j];
                let paired = (hits + 1, error - delta);
                if paired > best {
                    best = paired;
                }
            }
            scores[i + 1][j + 1] = best;
        }
    }
    let mut pairs = vec![None; expected.len()];
    let (mut i, mut j) = (expected.len(), actual.len());
    while i > 0 && j > 0 {
        let score = scores[i][j];
        if score == scores[i - 1][j] {
            i -= 1;
        } else if score == scores[i][j - 1] {
            j -= 1;
        } else {
            pairs[i - 1] = Some(j - 1);
            i -= 1;
            j -= 1;
        }
    }
    pairs
}

fn beat_grid(events: &[Event], end: f64) -> Vec<f64> {
    events
        .iter()
        .enumerate()
        .flat_map(|(i, event)| {
            timing_analyzer::grid::segment_beat_times(
                event.time,
                60.0 / event.bpm,
                events.get(i + 1).map(|next| next.time),
                end,
            )
        })
        .collect()
}

fn score_beats(
    reference: &[f64],
    output: &[f64],
    expected: &[Event],
    actual: &[Event],
    start: f64,
    end: f64,
) -> (usize, usize, usize) {
    let mut compare_ref = Vec::new();
    let mut compare_out = Vec::new();
    for (left, right, ref_bpm, out_bpm) in tempo_intervals(expected, actual, start, end) {
        let ref_beats = beats_in(reference, left, right);
        let out_beats = beats_in(output, left, right);
        let (error, factor) = bpm_error(ref_bpm, out_bpm);
        if factor > 1 && error <= BPM_TOLERANCE {
            // Keep one regular phase of the denser grid for this entire span.
            // Cutting its count alone would hide a displaced slow grid.
            if ref_bpm > out_bpm {
                compare_ref.extend(common_pulse(ref_beats, out_beats, factor));
                compare_out.extend_from_slice(out_beats);
            } else {
                compare_ref.extend_from_slice(ref_beats);
                compare_out.extend(common_pulse(out_beats, ref_beats, factor));
            }
        } else {
            compare_ref.extend_from_slice(ref_beats);
            compare_out.extend_from_slice(out_beats);
        }
    }
    (
        beat_matches(&compare_ref, &compare_out),
        compare_out.len(),
        compare_ref.len(),
    )
}

fn beats_in(beats: &[f64], start: f64, end: f64) -> &[f64] {
    &beats[beats.partition_point(|&beat| beat < start)..beats.partition_point(|&beat| beat < end)]
}

fn common_pulse(fast: &[f64], slow: &[f64], factor: usize) -> Vec<f64> {
    (0..factor.min(fast.len()))
        .map(|phase| {
            fast.iter()
                .copied()
                .skip(phase)
                .step_by(factor)
                .collect::<Vec<_>>()
        })
        .max_by_key(|pulse| (beat_matches(pulse, slow), pulse.len()))
        .unwrap_or_default()
}

fn beat_matches(expected: &[f64], actual: &[f64]) -> usize {
    let (mut r, mut a, mut hits) = (0, 0, 0);
    while r < expected.len() && a < actual.len() {
        let delta = actual[a] - expected[r];
        if delta < -BEAT_TOLERANCE {
            a += 1;
        } else if delta > BEAT_TOLERANCE {
            r += 1;
        } else {
            a += 1;
            r += 1;
            hits += 1;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_multiples_need_a_shared_phase() {
        let expected = [Event {
            time: 0.0,
            bpm: 120.0,
        }];
        let actual = [Event {
            time: 0.0,
            bpm: 360.0,
        }];
        let reference_beats = [0.0, 0.5, 1.0, 1.5];
        let output_beats: Vec<_> = (0..12).map(|n| f64::from(n) / 6.0).collect();
        assert_eq!(
            score_beats(
                &reference_beats,
                &output_beats,
                &expected,
                &actual,
                0.0,
                2.0
            ),
            (4, 4, 4)
        );
        assert_eq!(
            score_beats(
                &output_beats,
                &reference_beats,
                &actual,
                &expected,
                0.0,
                2.0
            ),
            (4, 4, 4)
        );
        let displaced: Vec<_> = output_beats.iter().map(|beat| beat + 0.06).collect();
        assert_eq!(
            score_beats(&reference_beats, &displaced, &expected, &actual, 0.0, 2.0),
            (0, 4, 4)
        );
    }

    #[test]
    fn tempo_cut_requires_both_sides_to_match() {
        let events = [
            Event {
                time: 0.0,
                bpm: 125.0,
            },
            Event {
                time: 1.0,
                bpm: 250.0,
            },
            Event {
                time: 2.0,
                bpm: 140.0,
            },
        ];
        let expected = cuts(&events, 0.0, 3.0, 0.01);
        assert_eq!(expected.len(), 1);
        let correct = Cut {
            time: 2.02,
            before: 125.0,
            after: 280.0,
        };
        assert_eq!(cut_matches(&expected, &[correct]), vec![Some(0)]);
        let wrong_before = Cut {
            time: 2.02,
            before: 175.0,
            after: 280.0,
        };
        assert_eq!(cut_matches(&expected, &[wrong_before]), vec![None]);
        assert!(bpm_error(120.0, 180.0).0 > BPM_TOLERANCE);
        assert!(bpm_error(20.0, 190.0).0 > BPM_TOLERANCE);
    }

    #[test]
    fn dense_cuts_use_one_to_one_matches_and_choose_the_closest_pair() {
        let change = |time| Cut {
            time,
            before: 120.0,
            after: 135.0,
        };
        let expected = [change(1.0), change(1.02)];
        assert_eq!(
            cut_matches(&expected, &[change(1.018)]),
            vec![None, Some(0)]
        );
        assert_eq!(
            cut_matches(&expected, &[change(0.985), change(1.004)]),
            vec![Some(0), Some(1)]
        );
    }

    #[test]
    fn correct_bpm_can_fail_on_extra_cuts_and_a_displaced_beat_grid() {
        let score = CaseScore {
            bpm_mae: 0.0,
            bpm_coverage: 1.0,
            cuts: Matches {
                hits: 0,
                reference: 0,
                output: 1,
            },
            beats: Matches {
                hits: 0,
                reference: 100,
                output: 100,
            },
            range: None,
        };
        assert_eq!(score.checks(), [true, false, false]);
        assert!((score.out_of_100() - 100.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn report_score_rewards_correctly_empty_cuts_and_balances_beat_errors() {
        let mut score = CaseScore {
            bpm_mae: 0.0,
            bpm_coverage: 1.0,
            cuts: Matches {
                hits: 0,
                reference: 0,
                output: 0,
            },
            beats: Matches {
                hits: 10,
                reference: 10,
                output: 10,
            },
            range: None,
        };
        assert_eq!(score.out_of_100(), 100.0);
        score.beats.output = 15;
        assert!((score.out_of_100() - 280.0 / 3.0).abs() < 1e-9);
        score.beats.output = 10;
        score.beats.reference = 15;
        assert!((score.out_of_100() - 280.0 / 3.0).abs() < 1e-9);
    }
}
