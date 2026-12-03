use std::fs::File;
use std::path::Path;

use symphonia::core::audio::{AudioBufferRef, SampleBuffer, SignalSpec};
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::error::{Result, TimingError};

#[derive(Clone, Debug)]
pub struct MonoAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl MonoAudio {
    pub fn duration(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.samples.len() as f64 / f64::from(self.sample_rate)
        }
    }
}

/// Keep fully silent input intact for the detector's usual error reporting.
pub(crate) fn analysis_start(samples: &[f32], trim: bool) -> usize {
    if trim {
        samples
            .iter()
            .position(|&sample| sample != 0.0)
            .unwrap_or(0)
    } else {
        0
    }
}

pub fn load_mono(path: &Path, target_sample_rate: u32) -> Result<MonoAudio> {
    let file = File::open(path).map_err(|source| TimingError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|err| TimingError::Decode(err.to_string()))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
        .ok_or_else(|| TimingError::Decode("no supported audio track".into()))?
        .clone();

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|err| TimingError::Decode(err.to_string()))?;

    let track_id = track.id;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut spec: Option<SignalSpec> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(TimingError::Decode(err.to_string())),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(TimingError::Decode(err.to_string())),
        };

        let decoded_spec = *decoded.spec();
        if spec.is_none() {
            spec = Some(decoded_spec);
        }
        if sample_buf
            .as_ref()
            .is_none_or(|buf| buf.capacity() < decoded.capacity())
        {
            sample_buf = Some(SampleBuffer::<f32>::new(
                decoded.capacity() as u64,
                decoded_spec,
            ));
        }

        if let Some(buf) = sample_buf.as_mut() {
            copy_decoded(decoded, buf);
            interleaved.extend_from_slice(buf.samples());
        }
    }

    let spec = spec.ok_or(TimingError::EmptyAudio)?;
    if interleaved.is_empty() {
        return Err(TimingError::EmptyAudio);
    }

    let channels = spec.channels.count().max(1);
    let mut mono = mix_down(&interleaved, channels);
    let native_rate = spec.rate;
    let keep_native = native_rate == 44_100 || native_rate == 48_000;
    let out_rate = if keep_native {
        native_rate
    } else {
        target_sample_rate
    };

    if native_rate != out_rate {
        mono = resample_linear(&mono, native_rate, out_rate);
    }

    if mono.is_empty() {
        return Err(TimingError::EmptyAudio);
    }

    Ok(MonoAudio {
        samples: mono,
        sample_rate: out_rate,
    })
}

fn copy_decoded(decoded: AudioBufferRef<'_>, buf: &mut SampleBuffer<f32>) {
    buf.copy_interleaved_ref(decoded);
}

fn mix_down(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    let mut mono = Vec::with_capacity(interleaved.len() / channels);
    let mut channel_energy = vec![0.0; channels];
    let mut sum_energy = 0.0;
    let mut stereo_abs_product = 0.0;
    let inv = 1.0 / channels as f32;
    for frame in interleaved.chunks_exact(channels) {
        let mut sum = 0.0;
        for (&sample, energy) in frame.iter().zip(&mut channel_energy) {
            sum += sample;
            *energy += f64::from(sample).powi(2);
        }
        if let [left, right] = frame {
            stereo_abs_product += (f64::from(*left) * f64::from(*right)).abs();
        }
        sum_energy += f64::from(sum).powi(2);
        mono.push(sum * inv);
    }

    // Uncorrelated channels add in power. A sum over 10 dB below that
    // level indicates destructive cancellation. Keep a single channel for
    // the entire recording so transients survive without switching at cuts.
    let power = channel_energy.iter().sum::<f64>();
    // Stereo channels can be copies with opposite polarity in just one
    // passage. Their absolute samples still correlate, though the global
    // signed sum can retain most of the recording's power.
    let polarity_changes = channels == 2
        && stereo_abs_product > 0.99 * (channel_energy[0] * channel_energy[1]).sqrt()
        && power + 2.0 * stereo_abs_product - sum_energy > 0.02 * power;
    if sum_energy < 0.1 * power || polarity_changes {
        let mut strongest = 0;
        for ch in 1..channels {
            if channel_energy[ch] > channel_energy[strongest] {
                strongest = ch;
            }
        }
        for (out, frame) in mono.iter_mut().zip(interleaved.chunks_exact(channels)) {
            *out = frame[strongest];
        }
    }
    mono
}

fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let n_out = ((input.len() as f64) / ratio).floor() as usize;
    let last = (input.len() - 1) as f64;
    let mut out = Vec::with_capacity(n_out);
    for i in 0..n_out {
        let src = i as f64 * ratio;
        let i0 = src.floor().clamp(0.0, last) as usize;
        let i1 = (i0 + 1).min(input.len() - 1);
        let frac = (src - i0 as f64) as f32;
        out.push(input[i0] * (1.0 - frac) + input[i1] * frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::resample_linear;

    #[test]
    fn downmix_preserves_cancelled_transients_and_normal_stereo_averages() {
        let pulse = [0.0, 0.75, -0.5, 0.25, 0.0];
        for gain in [-1.0, -0.97] {
            let stereo: Vec<_> = pulse.iter().flat_map(|&s| [s, gain * s]).collect();
            assert_eq!(super::mix_down(&stereo, 2), pulse);
        }
        let mixed_polarity: Vec<_> = pulse
            .iter()
            .enumerate()
            .flat_map(|(i, &sample)| [sample, if i < 2 { sample } else { -sample }])
            .collect();
        assert_eq!(super::mix_down(&mixed_polarity, 2), pulse);
        let ordinary = [0.25, 0.75, -0.25, 0.5, 0.0, 0.0];
        assert_eq!(super::mix_down(&ordinary, 2), [0.5, 0.125, 0.0]);
        // An active channel surrounded by silence is not cancellation.
        assert_eq!(super::mix_down(&[0.0, 0.75, 0.0], 3), [0.25]);
    }

    #[test]
    fn resample_identity() {
        let x = vec![0.0, 0.5, 1.0];
        assert_eq!(resample_linear(&x, 44_100, 44_100), x);
    }
}
