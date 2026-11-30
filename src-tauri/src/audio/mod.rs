//! Speaker output. The cpal stream is not `Send`, so `AudioOut` is created and kept
//! on the engine thread; the device callback pulls from a lock-free ring buffer.
//!
//! A jitter buffer (`set_buffering`) absorbs bursty sources: the digital decoder
//! delivers voice in 60 ms chunks, so playback waits until enough is queued and
//! re-primes after an underrun instead of stuttering sample by sample.

use crate::dsp::filter::lowpass;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub struct AudioOut {
    _stream: cpal::Stream,
    prod: HeapProd<f32>,
    out_rate: u32,
    resampler: Resampler,
    volume: f32,
    /// Samples (at out_rate) the callback waits for before (re)starting playback.
    prebuffer: Arc<AtomicUsize>,
    /// Queue length (at out_rate) above which new audio is dropped to bound latency.
    max_queue: usize,
    scratch: Vec<f32>,
}

impl AudioOut {
    /// Opens the default output device. `in_rate` is the rate `push` is fed with.
    pub fn new(in_rate: u32) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no audio output device")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let out_rate = config.sample_rate;

        // 2 s of capacity; `push` keeps the fill level well below that.
        let (prod, cons) = HeapRb::<f32>::new(out_rate as usize * 2).split();
        let prebuffer = Arc::new(AtomicUsize::new(0));
        let pb = prebuffer.clone();
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(&device, config, cons, pb),
            cpal::SampleFormat::I16 => build::<i16>(&device, config, cons, pb),
            cpal::SampleFormat::I32 => build::<i32>(&device, config, cons, pb),
            cpal::SampleFormat::U16 => build::<u16>(&device, config, cons, pb),
            f => return Err(format!("unsupported audio sample format {f}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;

        let mut out = Self {
            _stream: stream,
            prod,
            out_rate,
            resampler: Resampler::new(in_rate, out_rate),
            volume: 0.5,
            prebuffer,
            max_queue: 0,
            scratch: Vec::new(),
        };
        out.set_buffering(60, 250);
        Ok(out)
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 2.0);
    }

    pub fn set_input_rate(&mut self, in_rate: u32) {
        self.resampler = Resampler::new(in_rate, self.out_rate);
    }

    /// Jitter buffer: wait for `prebuffer_ms` before playing; drop input above `max_ms` queued.
    pub fn set_buffering(&mut self, prebuffer_ms: u32, max_ms: u32) {
        let ms = |v: u32| self.out_rate as usize * v as usize / 1000;
        self.prebuffer.store(ms(prebuffer_ms), Ordering::Relaxed);
        self.max_queue = ms(max_ms.max(prebuffer_ms + 40));
    }

    pub fn push(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.scratch.clear();
        self.resampler.process(samples, &mut self.scratch);
        let vol = self.volume;
        self.scratch
            .iter_mut()
            .for_each(|s| *s = (*s * vol).clamp(-1.0, 1.0));
        // Bound latency: if the device consumes slower than the source produces, drop
        // this block instead of letting the delay grow.
        if self.prod.occupied_len() + self.scratch.len() > self.max_queue {
            return;
        }
        self.prod.push_slice(&self.scratch);
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut cons: HeapCons<f32>,
    prebuffer: Arc<AtomicUsize>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut playing = false;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                if !playing && cons.occupied_len() >= prebuffer.load(Ordering::Relaxed) {
                    playing = true;
                }
                for frame in data.chunks_mut(channels) {
                    let v = if playing { cons.try_pop() } else { None };
                    if playing && v.is_none() {
                        // Underrun: go quiet and wait for the buffer to refill.
                        playing = false;
                    }
                    let s = T::from_sample(v.unwrap_or(0.0));
                    frame.iter_mut().for_each(|o| *o = s);
                }
            },
            |err| eprintln!("audio stream error: {err}"),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Sample-rate converter: FIR interpolation for integer up-ratios (e.g. 8k -> 48k,
/// clean for decoded voice), pass-through for equal rates, linear otherwise.
enum Resampler {
    Passthrough,
    Interp(Interpolator),
    Linear(LinearResampler),
}

impl Resampler {
    fn new(in_rate: u32, out_rate: u32) -> Self {
        if in_rate == out_rate {
            Resampler::Passthrough
        } else if out_rate > in_rate && out_rate % in_rate == 0 {
            Resampler::Interp(Interpolator::new((out_rate / in_rate) as usize))
        } else {
            Resampler::Linear(LinearResampler::new(in_rate, out_rate))
        }
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        match self {
            Resampler::Passthrough => out.extend_from_slice(input),
            Resampler::Interp(i) => i.process(input, out),
            Resampler::Linear(l) => l.process(input, out),
        }
    }
}

/// Polyphase interpolator by an integer factor with a windowed-sinc anti-imaging filter.
struct Interpolator {
    factor: usize,
    /// phases[p][k] = h[p + k*factor] * factor
    phases: Vec<Vec<f32>>,
    hist: Vec<f32>,
}

impl Interpolator {
    fn new(factor: usize) -> Self {
        let per_phase = 16;
        let taps = lowpass(factor * per_phase, 0.45 / factor as f32);
        let phases = (0..factor)
            .map(|p| {
                (0..per_phase)
                    .map(|k| taps[p + k * factor] * factor as f32)
                    .collect()
            })
            .collect();
        Self {
            factor,
            phases,
            hist: vec![0.0; per_phase],
        }
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let n = self.hist.len();
        for &x in input {
            self.hist.rotate_right(1);
            self.hist[0] = x;
            for p in 0..self.factor {
                let mut acc = 0.0;
                for k in 0..n {
                    acc += self.phases[p][k] * self.hist[k];
                }
                out.push(acc);
            }
        }
    }
}

/// Linear-interpolation sample-rate converter (fallback for non-integer ratios).
struct LinearResampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl LinearResampler {
    fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            step: in_rate as f64 / out_rate as f64,
            pos: 0.0,
            last: 0.0,
        }
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        // `pos` is relative to `last` (index -1) .. input[0] (index 0).
        while self.pos < input.len() as f64 {
            let i = self.pos.floor() as isize;
            let frac = (self.pos - i as f64) as f32;
            let a = if i < 1 {
                self.last
            } else {
                input[i as usize - 1]
            };
            let b = input[i.max(0) as usize];
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= input.len() as f64;
        if let Some(&l) = input.last() {
            self.last = l;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn linear_resampler_ratio() {
        let mut r = LinearResampler::new(48_000, 44_100);
        let mut out = Vec::new();
        for _ in 0..100 {
            r.process(&[0.5; 480], &mut out);
        }
        assert!((out.len() as i64 - 44_100).abs() <= 2, "{}", out.len());
        assert!(out[10..].iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn interpolator_keeps_tone_and_removes_images() {
        // 1 kHz tone at 8 kHz -> 48 kHz: tone kept at unity, image at 7 kHz removed.
        let mut it = Interpolator::new(6);
        let input: Vec<f32> = (0..8000)
            .map(|i| (2.0 * PI * 1000.0 * i as f32 / 8000.0).sin())
            .collect();
        let mut out = Vec::new();
        it.process(&input, &mut out);
        assert_eq!(out.len(), 48_000);
        let amp = |f: f32| {
            let s = &out[4800..];
            let (mut re, mut im) = (0f32, 0f32);
            for (i, v) in s.iter().enumerate() {
                let w = 2.0 * PI * f * i as f32 / 48_000.0;
                re += v * w.cos();
                im -= v * w.sin();
            }
            2.0 * (re * re + im * im).sqrt() / s.len() as f32
        };
        assert!((amp(1000.0) - 1.0).abs() < 0.05, "tone {}", amp(1000.0));
        assert!(amp(7000.0) < 0.01, "image {}", amp(7000.0));
    }
}
