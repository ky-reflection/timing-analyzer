use std::path::PathBuf;

use clap::Parser;
use timing_analyzer::auto_range::analyze_file_auto_range;
use timing_analyzer::{analyze_file, AnalyzerConfig};

#[derive(Parser, Debug)]
#[command(
    name = "timing-analyzer",
    about = "Beat-grid, BPM-map, and offset analyzer for rhythm-game charting"
)]
struct Cli {
    /// Input audio file (WAV, MP3, Ogg Vorbis, FLAC, AAC/M4A, ...)
    input: PathBuf,
    /// Pretty-print JSON output
    #[arg(long)]
    pretty: bool,
    /// Print analysis summary, candidates, segments, and range trials to stderr
    #[arg(long)]
    verbose: bool,
    /// Lower bound of the BPM search range
    #[arg(long, default_value_t = 60.0)]
    bpm_min: f64,
    /// Upper bound of the BPM search range
    #[arg(long, default_value_t = 300.0)]
    bpm_max: f64,
    /// Try 60–300, 60–400, and 35–400 BPM ranges and pick the best onset alignment
    #[arg(long, conflicts_with_all = ["bpm_min", "bpm_max"])]
    auto_range: bool,
    /// Start fitting at the first non-zero decoded sample (timestamps remain file-relative)
    #[arg(long)]
    trim_leading_silence: bool,
}

fn main() {
    let cli = Cli::parse();
    let config = AnalyzerConfig {
        bpm_min: cli.bpm_min,
        bpm_max: cli.bpm_max,
        trim_leading_silence: cli.trim_leading_silence,
        ..AnalyzerConfig::default()
    };

    let result = if cli.auto_range {
        analyze_file_auto_range(&cli.input, &config).map(|result| {
            if cli.verbose {
                for (i, trial) in result.trials.iter().enumerate() {
                    let selected = if i == result.selected {
                        " (selected)"
                    } else {
                        ""
                    };
                    eprintln!(
                        "range {}–{} BPM | onset alignment {:.3}{selected}",
                        trial.bpm_min, trial.bpm_max, trial.alignment
                    );
                }
            }
            result.analysis
        })
    } else {
        analyze_file(&cli.input, &config)
    };
    match result {
        Ok(analysis) => {
            if cli.verbose {
                eprintln!(
                    "duration={:.3}s onsets={} mode={:?} bar={:.3}s confidence={:.3}",
                    analysis.duration,
                    analysis.onsets.len(),
                    analysis.mode,
                    analysis.bar_seconds,
                    analysis.confidence
                );
                for (i, cand) in analysis.candidates.iter().enumerate() {
                    eprintln!(
                        "  candidate[{i}] bpm={:.4} phase={:.6} score={:.4}",
                        cand.bpm, cand.phase, cand.score
                    );
                }
                if !analysis.windows.is_empty() {
                    eprintln!(
                        "windows={} hop≈{:.3}s",
                        analysis.windows.len(),
                        if analysis.windows.len() >= 2 {
                            analysis.windows[1].start - analysis.windows[0].start
                        } else {
                            analysis.bar_seconds
                        }
                    );
                }
                for seg in &analysis.segments {
                    eprintln!(
                        "  segment t={:.4} bpm={:.4} conf={:.3}",
                        seg.start_time, seg.bpm, seg.confidence
                    );
                }
            }
            let map = analysis.timing_map();
            let json = if cli.pretty {
                serde_json::to_string_pretty(&map).expect("serialize")
            } else {
                serde_json::to_string(&map).expect("serialize")
            };
            println!("{json}");
        }
        Err(err) => {
            eprintln!("timing-analyzer: {err}");
            std::process::exit(1);
        }
    }
}
