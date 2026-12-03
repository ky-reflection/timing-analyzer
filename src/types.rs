use serde::Serialize;

/// Instantaneous onset evidence. Times are always seconds (`f64`), never sample indices.
#[derive(Clone, Debug, Serialize)]
pub struct Onset {
    pub time: f64,
    pub strength: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempoCandidate {
    pub bpm: f64,
    pub phase: f64,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempoWindow {
    pub start: f64,
    pub end: f64,
    pub center: f64,
    pub candidates: Vec<TempoCandidate>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempoState {
    pub window_index: usize,
    pub bpm: f64,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Beat {
    pub time: f64,
    pub strength: f32,
    pub confidence: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempoSegment {
    pub start_time: f64,
    pub bpm: f64,
    pub confidence: f32,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TempoMode {
    Constant,
    Variable,
}

/// Full analysis retained for UI / V1 (windows, path, residuals).
#[derive(Clone, Debug, Serialize)]
pub struct Analysis {
    pub onsets: Vec<Onset>,
    pub windows: Vec<TempoWindow>,
    pub path: Vec<TempoState>,
    pub beats: Vec<Beat>,
    pub segments: Vec<TempoSegment>,
    pub candidates: Vec<TempoCandidate>,
    pub offset: f64,
    pub confidence: f32,
    pub duration: f64,
    pub mode: TempoMode,
    /// Reference bar duration used to size the tracking windows.
    pub bar_seconds: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempoEvent {
    pub time: f64,
    pub bpm: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MeterEvent {
    pub time: f64,
    pub numerator: u32,
    pub denominator: u32,
}

/// Chart-facing export. Meter is empty until V3.
#[derive(Clone, Debug, Serialize)]
pub struct TimingMap {
    pub offset: f64,
    pub tempo: Vec<TempoEvent>,
    pub meter: Vec<MeterEvent>,
    pub confidence: f32,
    pub mode: TempoMode,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<TempoCandidate>,
}

impl Analysis {
    /// Restore absolute timestamps after analyzing a slice of the recording.
    /// Candidate phases are absolute-time residues within their own periods.
    pub(crate) fn restore_timeline(&mut self, start: usize, length: usize, rate: u32) {
        if start == 0 {
            return;
        }
        let shift = start as f64 / f64::from(rate);
        self.duration = length as f64 / f64::from(rate);
        self.offset += shift;
        for onset in &mut self.onsets {
            onset.time += shift;
        }
        for beat in &mut self.beats {
            beat.time += shift;
        }
        for segment in &mut self.segments {
            segment.start_time += shift;
        }
        for window in &mut self.windows {
            window.start += shift;
            window.center += shift;
            window.end += shift;
        }
        for candidate in self.candidates.iter_mut().chain(
            self.windows
                .iter_mut()
                .flat_map(|window| &mut window.candidates),
        ) {
            candidate.phase = (candidate.phase + shift).rem_euclid(60.0 / candidate.bpm);
        }
    }

    pub fn timing_map(&self) -> TimingMap {
        TimingMap {
            offset: self.offset,
            tempo: self
                .segments
                .iter()
                .map(|seg| TempoEvent {
                    time: seg.start_time,
                    bpm: seg.bpm,
                })
                .collect(),
            meter: Vec::new(),
            confidence: self.confidence,
            mode: self.mode,
            candidates: self.candidates.clone(),
        }
    }
}
