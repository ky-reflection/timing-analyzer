//! Shared test helpers. Not part of the public crate API.

#[cfg(test)]
pub fn click_track(
    sample_rate: u32,
    duration: f64,
    bpm: f64,
    offset: f64,
    eighths: bool,
) -> Vec<f32> {
    piecewise_click_track(
        sample_rate,
        duration,
        offset,
        &[(offset, if eighths { -bpm } else { bpm })],
    )
}

/// `segments` are `(start_time, bpm)`. Negative bpm means also emit 8ths.
#[cfg(test)]
pub fn piecewise_click_track(
    sample_rate: u32,
    duration: f64,
    offset: f64,
    segments: &[(f64, f64)],
) -> Vec<f32> {
    let n = (f64::from(sample_rate) * duration) as usize;
    let mut samples = vec![0.0f32; n];
    let sr = f64::from(sample_rate);
    let click_len = ((0.002 * sr).round() as usize).max(4);

    for (i, &(start, raw_bpm)) in segments.iter().enumerate() {
        let eighths = raw_bpm < 0.0;
        let bpm = raw_bpm.abs();
        let period = 60.0 / bpm;
        let step = if eighths { period * 0.5 } else { period };
        let end = segments.get(i + 1).map(|(t, _)| *t).unwrap_or(duration);
        let mut t = if i == 0 { offset } else { start };
        while t < end && t < duration {
            let idx = (t * sr).round() as usize;
            for k in 0..click_len {
                if idx + k < n {
                    let env = 1.0 - k as f32 / click_len as f32;
                    samples[idx + k] += 0.95 * env;
                }
            }
            t += step;
        }
    }
    samples
}
