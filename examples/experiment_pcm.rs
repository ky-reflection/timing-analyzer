use std::{
    env,
    error::Error,
    io::{self, Write},
    path::Path,
};
use timing_analyzer::{detect_onsets, load_mono, AnalyzerConfig};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let audio_path = args
        .next()
        .ok_or("usage: experiment_pcm AUDIO [--onsets]")?;
    let config = AnalyzerConfig::default();
    let audio = load_mono(Path::new(&audio_path), config.target_sample_rate)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    match args.next() {
        Some(flag) if flag == "--onsets" && args.next().is_none() => {
            for onset in detect_onsets(&audio.samples, audio.sample_rate, &config)? {
                writeln!(out, "{:.9} {:.8}", onset.time, onset.strength)?;
            }
        }
        None => {
            out.write_all(&audio.sample_rate.to_le_bytes())?;
            for sample in audio.samples {
                out.write_all(&sample.to_le_bytes())?;
            }
        }
        _ => return Err("usage: experiment_pcm AUDIO [--onsets]".into()),
    }
    out.flush()?;
    Ok(())
}
