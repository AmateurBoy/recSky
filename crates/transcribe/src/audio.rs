//! Recorded tracks (48 kHz stereo or mono, 16-bit) into what whisper reads: 16 kHz mono `f32`.

use rubato::{FftFixedIn, Resampler};

/// whisper's sample rate.
pub const RATE: u32 = 16_000;
const CHUNK: usize = 1024;

/// Streams interleaved 16-bit frames at any rate into 16 kHz mono. Channels are averaged. Output
/// sample `n` is the input at time `n / 16000`: the resampler's delay is dropped and [`finish`]
/// trims the end to the input's duration, so timestamps match the recording.
///
/// [`finish`]: To16kMono::finish
pub struct To16kMono {
    channels: usize,
    rate: u32,
    resampler: Option<FftFixedIn<f32>>,
    /// Mono input not yet resampled.
    pending: Vec<f32>,
    in_frames: u64,
    out_frames: u64,
    /// Output samples still to drop: the resampler's delay.
    skip: usize,
}

impl To16kMono {
    pub fn new(rate: u32, channels: u16) -> Self {
        assert!(
            rate > 0 && channels > 0,
            "rate and channels must be positive"
        );
        let resampler = (rate != RATE).then(|| {
            FftFixedIn::new(rate as usize, RATE as usize, CHUNK, 2, 1)
                .expect("positive sample rates")
        });
        let skip = resampler.as_ref().map(|r| r.output_delay()).unwrap_or(0);
        Self {
            channels: channels as usize,
            rate,
            resampler,
            pending: Vec::new(),
            in_frames: 0,
            out_frames: 0,
            skip,
        }
    }

    /// Converts `interleaved` (whole frames) and appends the result to `out`.
    pub fn push(&mut self, interleaved: &[i16], out: &mut Vec<f32>) {
        let ch = self.channels;
        let scale = 1.0 / (ch as f32 * 32768.0);
        let mono = interleaved
            .chunks_exact(ch)
            .map(|f| f.iter().map(|&s| s as f32).sum::<f32>() * scale);
        self.in_frames += (interleaved.len() / ch) as u64;
        if self.resampler.is_none() {
            let before = out.len();
            out.extend(mono);
            self.out_frames += (out.len() - before) as u64;
            return;
        }
        self.pending.extend(mono);
        loop {
            let r = self.resampler.as_mut().unwrap();
            let need = r.input_frames_next();
            if self.pending.len() < need {
                break;
            }
            let res = r
                .process(&[&self.pending[..need]], None)
                .expect("input of the size asked for");
            self.pending.drain(..need);
            self.emit(&res[0], u64::MAX, out);
        }
    }

    /// Flushes what is left; the total output is then the input's duration at 16 kHz.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let want = (self.in_frames * RATE as u64 + self.rate as u64 / 2) / self.rate as u64;
        if self.resampler.is_none() {
            return;
        }
        if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            let r = self.resampler.as_mut().unwrap();
            let res = r
                .process_partial(Some(&[&pending[..]]), None)
                .expect("a partial chunk");
            self.emit(&res[0], want, out);
        }
        // The delay line still holds the last samples; push silence through until they are out.
        let mut guard = 0;
        while self.out_frames < want && guard < 64 {
            let r = self.resampler.as_mut().unwrap();
            let res = r.process_partial(None::<&[&[f32]]>, None).expect("a flush");
            self.emit(&res[0], want, out);
            guard += 1;
        }
    }

    fn emit(&mut self, data: &[f32], limit: u64, out: &mut Vec<f32>) {
        let skip = self.skip.min(data.len());
        self.skip -= skip;
        let room = limit.saturating_sub(self.out_frames) as usize;
        let take = (data.len() - skip).min(room);
        out.extend_from_slice(&data[skip..skip + take]);
        self.out_frames += take as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// Power of `freq` in `x` (Goertzel), normalised by length.
    fn power(x: &[f32], rate: f32, freq: f32) -> f32 {
        let w = 2.0 * PI * freq / rate;
        let c = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0f32, 0.0f32);
        for &v in x {
            let s = v + c * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len() as f32 * x.len() as f32)
    }

    /// `secs` of silence, then a 440 Hz tone until `total`, as interleaved frames.
    fn tone_after(rate: u32, channels: u16, secs: f32, total: f32) -> Vec<i16> {
        let n = (rate as f32 * total) as usize;
        let start = (rate as f32 * secs) as usize;
        let mut v = Vec::with_capacity(n * channels as usize);
        for i in 0..n {
            let s = if i < start {
                0
            } else {
                ((2.0 * PI * 440.0 * i as f32 / rate as f32).sin() * 16000.0) as i16
            };
            for _ in 0..channels {
                v.push(s);
            }
        }
        v
    }

    fn convert(rate: u32, channels: u16, input: &[i16], block: usize) -> Vec<f32> {
        let mut c = To16kMono::new(rate, channels);
        let mut out = Vec::new();
        for part in input.chunks(block * channels as usize) {
            c.push(part, &mut out);
        }
        c.finish(&mut out);
        out
    }

    fn onset(x: &[f32]) -> usize {
        x.iter().position(|v| v.abs() > 0.1).unwrap()
    }

    #[test]
    fn passes_16k_mono_through() {
        let input: Vec<i16> = vec![0, 16384, -32768, 32767];
        let out = convert(16_000, 1, &input, 3);
        assert_eq!(out, vec![0.0, 0.5, -1.0, 32767.0 / 32768.0]);
    }

    #[test]
    fn resamples_48k_stereo_keeping_pitch_length_and_timing() {
        let input = tone_after(48_000, 2, 1.0, 3.0);
        // Odd block sizes: the reader hands over whatever it has.
        let out = convert(48_000, 2, &input, 777);
        assert_eq!(out.len(), 48_000);
        let at = onset(&out);
        assert!((at as i64 - 16_000).abs() < 40, "onset at {at}");
        let body = &out[20_000..44_000];
        assert!(power(body, 16_000.0, 440.0) > 100.0 * power(body, 16_000.0, 1000.0));
        let peak = body.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 16000.0 / 32768.0).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn resamples_44k1_mono() {
        let input = tone_after(44_100, 1, 0.5, 2.0);
        let out = convert(44_100, 1, &input, 4096);
        assert_eq!(out.len(), 32_000);
        assert!((onset(&out) as i64 - 8_000).abs() < 40);
    }

    #[test]
    fn short_input_still_comes_out_whole() {
        let input = tone_after(48_000, 1, 0.0, 0.01);
        let out = convert(48_000, 1, &input, 10_000);
        assert_eq!(out.len(), 160);
    }
}
