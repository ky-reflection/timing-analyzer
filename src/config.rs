/// Analyzer parameters.
#[derive(Clone, Debug)]
pub struct AnalyzerConfig {
    /// Prefer 44100; 48000 is kept as-is. Other rates are resampled to this.
    pub target_sample_rate: u32,
    /// Start analysis at the first nonzero decoded sample and return file-relative times.
    pub trim_leading_silence: bool,
    pub bpm_min: f64,
    pub bpm_max: f64,
    pub global_candidates: usize,
    pub half_beat_weight: f64,
    pub fft_size: usize,
    pub hop_size: usize,
    pub min_onset_gap: f64,
    /// Assumed meter for window sizing only (V1 does not detect meter).
    pub beats_per_bar: f64,
    /// Sliding-window BPM monitor length, in bars (not the split grain).
    pub local_window_bars: f64,
    /// Lattice hop, in bars. Monitor grain only; splits land on bar/beat grid.
    pub local_hop_bars: f64,
    pub local_candidates: usize,
    /// Sliding-window |ΔBPM| that flags a change neighborhood (monitor).
    pub monitor_bpm_delta: f64,
    /// Relative grid-score gain required to accept a split.
    pub split_rel_gain: f64,
    /// Coarse stability windows (bars) for the constant-tempo fast path.
    pub stability_window_bars: f64,
    pub stability_hop_bars: f64,
    pub bpm_stability_threshold: f64,
    /// Residual-curve bin length, in bars.
    pub drift_bin_bars: f64,
    /// Subdivisions per beat the phase residual is measured against. 4 keeps
    /// 8ths and 16ths reinforcing the estimate instead of blurring it.
    pub drift_subdivision: f64,
    pub drift_min_onsets_per_bin: usize,
    /// Resultant length below which a bin is judged to have no grid at all.
    pub drift_min_coherence: f64,
    /// Fraction of measurable bins that must survive that test for the curve to
    /// be allowed to call a track constant. See `DriftCurve::coverage`.
    pub drift_min_coverage: f64,
    /// Cap on residual-curve points, so the segmentation DP stays cheap.
    pub drift_max_points: usize,
    /// Breakpoint penalty, in units of the curve's own noise variance.
    pub drift_split_penalty: f64,
    /// Slope breaks smaller than this (BPM) are noise, not tempo changes.
    pub drift_min_bpm_change: f64,
    /// How far the curve's BPM may sit from a folded fit and still be believed.
    ///
    /// The curve is far more precise but can alias — it only unwraps while the
    /// residual moves less than half a subdivision per bin, and past that its
    /// slope is off by whole alias steps of `60 / (subdivision · bin)`, tens of
    /// BPM at these settings. Folding a couple of bars is good to ~2 BPM, so a
    /// threshold between the two separates "refinement" from "aliased".
    pub drift_hint_tolerance: f64,
    /// Grid slip tolerated before a track stops counting as constant, in beats.
    pub constant_max_drift_beats: f64,
    pub min_segment_beats: f64,
    pub integer_snap: bool,
    /// Only snap BPM onto n / n/2 / n/4 when closer than this (BPM units).
    pub integer_snap_threshold: f64,
    /// Weaker-parity / stronger-parity beat energy above which a grid counts
    /// as uniformly occupied, used to settle B vs 2B.
    ///
    /// It is not zero: in a halved section the beats the halved grid lacks
    /// still get subdivision hits, which are weaker but not absent.
    ///
    /// This is an effect size. On its own it cannot separate a halftime
    /// section from a run of bad luck, because a short region's ratio is
    /// noisy — that is what `octave_evidence_min` is for.
    pub octave_uniformity_min: f64,
    /// Standard errors by which the two parities' per-beat energy must differ
    /// before a halftime section is believed.
    ///
    /// The companion to `octave_uniformity_min`: that one asks how big the gap
    /// is, this one asks whether it is real. Splitting them is what lets a long
    /// halved section pass on a modest ratio while a two-dozen-beat fluctuation
    /// with a similar ratio does not.
    pub octave_evidence_min: f64,
    /// Report a halftime section as its own segment at half the tempo.
    ///
    /// Off is defensible for charting: the beat grid does not actually move
    /// during a halftime section, only the note density, and keeping one BPM
    /// keeps measure numbering and note snapping intact. On is right when the
    /// track genuinely drops to half tempo.
    pub detect_halftime: bool,
    pub tempo_change_lambda: f64,
    pub octave_switch_penalty: f64,
    pub merge_bpm_threshold: f64,
    pub change_refine_coarse: f64,
    pub change_refine_fine: f64,
    /// Per-beat divergence of the two grids, in seconds, below which a local
    /// search cannot say *where* the change is.
    ///
    /// Moving a boundary by one beat displaces the incoming grid by
    /// `|60/b1 - 60/b2|`. When that is under the onset jitter, every candidate
    /// in the neighbourhood scores the same and the winner is noise — 150 → 152
    /// diverges by 5 ms per beat. The residual curve is not local and does not
    /// have this problem, so below this figure its crossing is the better crude.
    pub change_min_separation: f64,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        Self {
            target_sample_rate: 44_100,
            trim_leading_silence: false,
            bpm_min: 60.0,
            bpm_max: 300.0,
            global_candidates: 5,
            half_beat_weight: 0.5,
            fft_size: 2048,
            hop_size: 512,
            min_onset_gap: 0.030,
            beats_per_bar: 4.0,
            local_window_bars: 1.0,
            local_hop_bars: 1.0,
            local_candidates: 5,
            monitor_bpm_delta: 3.0,
            split_rel_gain: 0.01,
            stability_window_bars: 8.0,
            stability_hop_bars: 2.0,
            bpm_stability_threshold: 0.05,
            drift_bin_bars: 0.5,
            drift_subdivision: 4.0,
            drift_min_onsets_per_bin: 2,
            drift_min_coherence: 0.30,
            drift_min_coverage: 0.75,
            drift_max_points: 400,
            drift_split_penalty: 24.0,
            drift_min_bpm_change: 0.35,
            drift_hint_tolerance: 3.0,
            constant_max_drift_beats: 0.10,
            min_segment_beats: 4.0,
            integer_snap: true,
            integer_snap_threshold: 0.005,
            octave_uniformity_min: 0.55,
            octave_evidence_min: 4.0,
            detect_halftime: true,
            tempo_change_lambda: 0.65,
            octave_switch_penalty: 0.85,
            merge_bpm_threshold: 1.0,
            change_refine_coarse: 0.010,
            change_refine_fine: 0.001,
            change_min_separation: 0.012,
        }
    }
}

impl AnalyzerConfig {
    pub fn bar_seconds(&self, bpm: f64) -> f64 {
        let bpm = bpm.max(1.0);
        self.beats_per_bar * 60.0 / bpm
    }
}
