use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum TimingError {
    #[error("failed to open {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to decode audio: {0}")]
    Decode(String),
    #[error("audio is empty")]
    EmptyAudio,
    #[error("audio is too short for STFT ({duration:.3}s)")]
    TooShort { duration: f64 },
    #[error("invalid BPM range ({min}..={max}): require 0 < bpm_min <= bpm_max")]
    InvalidBpmRange { min: f64, max: f64 },
    #[error("not enough onsets to estimate tempo (found {0})")]
    TooFewOnsets(usize),
}

pub type Result<T> = std::result::Result<T, TimingError>;
