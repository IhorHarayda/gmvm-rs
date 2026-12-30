#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::archive::Archive;
use crate::{Error, Result};
use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub const SAMPLE_RATE: u32 = 44_100;
const MAX_AUDIO_SAMPLES: usize = SAMPLE_RATE as usize * 60 * 20 * 2;
#[cfg(not(target_arch = "wasm32"))]
const VIDEO_AUDIO_MAX_SAMPLES: usize = SAMPLE_RATE as usize * 2 * 2;

struct Clip {
    rate: f64,
    channels: usize,
    samples: Vec<i16>,
}

impl Clip {
    fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    fn byte_len(&self) -> usize {
        self.samples.len() * 2
    }
}

const INV_I16_SCALE: f32 = 1.0 / 32768.0;
const MAX_CACHED_CLIP_BYTES: usize = 24 * 1024 * 1024; // 24 MiB bounded decoded PCM budget for Xbox 360!

#[derive(Clone)]
pub(crate) enum SoundBlob {
    Bytes(Arc<[u8]>),
    VfsRange {
        path: Arc<str>,
        offset: u64,
        len: usize,
    },
}

struct Sound {
    name: Arc<str>,
    data: Option<SoundBlob>,
    path: Option<PathBuf>,
    group: i32,
    index: i32,
    gain: f64,
    pitch: f64,
    offset: f64,
    loop_start: f64,
    loop_end: f64,
    clip: Option<Arc<Clip>>,
}

#[derive(Clone, Debug)]
struct AudioEmitter {
    position: [f64; 3],
    velocity: [f64; 3],
    gain: f64,
    pitch: f64,
    falloff_ref: f64,
    falloff_max: f64,
    falloff_factor: f64,
    bus: i32,
}

impl Default for AudioEmitter {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            velocity: [0.0; 3],
            gain: 1.0,
            pitch: 1.0,
            falloff_ref: 100.0,
            falloff_max: 300.0,
            falloff_factor: 1.0,
            bus: 0,
        }
    }
}

/// Parameters for a single GameMaker 2022 LTS audio bus DSP effect slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AudioEffectParams {
    Bitcrusher {
        gain: f32,
        factor: f32,
        resolution: f32,
        mix: f32,
    },
    Delay {
        time: f32,
        feedback: f32,
        mix: f32,
    },
    Gain {
        gain: f32,
    },
    Hpf2 {
        cutoff: f32,
        q: f32,
    },
    Lpf2 {
        cutoff: f32,
        q: f32,
    },
    Reverb1 {
        size: f32,
        damp: f32,
        mix: f32,
    },
    Tremolo {
        rate: f32,
        intensity: f32,
        offset: f32,
        shape: i32,
    },
    PeakEq {
        freq: f32,
        q: f32,
        gain: f32,
    },
    HiShelf {
        freq: f32,
        q: f32,
        gain: f32,
    },
    LoShelf {
        freq: f32,
        q: f32,
        gain: f32,
    },
}

/// Snapshot of a GML audio bus (`audio_bus_main` or `audio_bus_create()`).
#[derive(Clone, Debug)]
pub(crate) struct AudioBusConfig {
    pub gain: f32,
    pub bypass: bool,
    pub effects: [Option<AudioEffectParams>; 8],
}

impl Default for AudioBusConfig {
    fn default() -> Self {
        Self {
            gain: 1.0,
            bypass: false,
            effects: [None; 8],
        }
    }
}

#[derive(Default)]
struct BiquadState {
    z1: [f32; 2],
    z2: [f32; 2],
}

impl BiquadState {
    #[inline]
    fn process_stereo(&mut self, b0: f32, b1: f32, b2: f32, a1: f32, a2: f32, buf: &mut [f32]) {
        for frame in buf.chunks_exact_mut(2) {
            for ch in 0..2 {
                let x = frame[ch];
                let y = b0 * x + self.z1[ch];
                self.z1[ch] = b1 * x - a1 * y + self.z2[ch];
                self.z2[ch] = b2 * x - a2 * y;
                frame[ch] = y;
            }
        }
    }
}

struct DelayState {
    ring: Vec<f32>,
    write_pos: usize,
}

impl DelayState {
    fn new(max_frames: usize) -> Self {
        Self {
            ring: vec![0.0; max_frames * 2],
            write_pos: 0,
        }
    }
}

struct ReverbComb {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl ReverbComb {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damp1: f32, damp2: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * damp2 + self.filter_store * damp1;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct ReverbAllpass {
    buf: Vec<f32>,
    idx: usize,
}

impl ReverbAllpass {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let bufout = self.buf[self.idx];
        let out = -input + bufout;
        self.buf[self.idx] = input + bufout * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct ReverbState {
    combs_l: [ReverbComb; 4],
    combs_r: [ReverbComb; 4],
    allpass_l: [ReverbAllpass; 2],
    allpass_r: [ReverbAllpass; 2],
}

impl ReverbState {
    fn new() -> Self {
        // Freeverb-derived prime tap lengths scaled for 44.1 kHz.
        Self {
            combs_l: [
                ReverbComb::new(1116),
                ReverbComb::new(1188),
                ReverbComb::new(1277),
                ReverbComb::new(1356),
            ],
            combs_r: [
                ReverbComb::new(1139),
                ReverbComb::new(1211),
                ReverbComb::new(1300),
                ReverbComb::new(1379),
            ],
            allpass_l: [ReverbAllpass::new(556), ReverbAllpass::new(441)],
            allpass_r: [ReverbAllpass::new(579), ReverbAllpass::new(464)],
        }
    }
}

#[derive(Default)]
struct EffectRuntimeState {
    biquad: BiquadState,
    delay: Option<DelayState>,
    reverb: Option<ReverbState>,
    crush_counter: f32,
    crush_hold: [f32; 2],
    tremolo_phase: f32,
}

struct AudioBusRuntime {
    config: AudioBusConfig,
    states: [EffectRuntimeState; 8],
    scratch: Vec<f32>,
}

impl Default for AudioBusRuntime {
    fn default() -> Self {
        Self {
            config: AudioBusConfig::default(),
            states: std::array::from_fn(|_| EffectRuntimeState::default()),
            scratch: Vec::new(),
        }
    }
}

impl AudioBusRuntime {
    #[inline]
    fn is_active(&self) -> bool {
        if !self.config.bypass && self.config.effects.iter().any(Option::is_some) {
            return true;
        }
        (self.config.gain - 1.0).abs() > 1e-6
    }

    fn process(&mut self, rate: u32, buf: &mut [f32]) {
        if !self.config.bypass {
            for (slot, eff) in self.config.effects.iter().enumerate() {
                let Some(params) = eff else {
                    continue;
                };
                apply_audio_effect(*params, &mut self.states[slot], rate, buf);
            }
        }
        let g = self.config.gain;
        if (g - 1.0).abs() > 1e-6 {
            for s in buf.iter_mut() {
                *s *= g;
            }
        }
    }
}

fn apply_audio_effect(
    params: AudioEffectParams,
    state: &mut EffectRuntimeState,
    rate: u32,
    buf: &mut [f32],
) {
    let sr = (rate.max(1)) as f32;
    match params {
        AudioEffectParams::Gain { gain } => {
            let g = gain.max(0.0);
            for s in buf.iter_mut() {
                *s *= g;
            }
        }
        AudioEffectParams::Bitcrusher {
            gain,
            factor,
            resolution,
            mix,
        } => {
            let step = factor.clamp(1.0, 100.0);
            let levels = 2.0f32.powf(resolution.clamp(2.0, 16.0) - 1.0);
            let mix = mix.clamp(0.0, 1.0);
            let gain = gain.max(0.0);
            for frame in buf.chunks_exact_mut(2) {
                state.crush_counter += 1.0;
                if state.crush_counter >= step {
                    state.crush_counter -= step;
                    state.crush_hold[0] = (frame[0] * levels).round() / levels;
                    state.crush_hold[1] = (frame[1] * levels).round() / levels;
                }
                frame[0] = frame[0] * (1.0 - mix) + state.crush_hold[0] * gain * mix;
                frame[1] = frame[1] * (1.0 - mix) + state.crush_hold[1] * gain * mix;
            }
        }
        AudioEffectParams::Delay {
            time,
            feedback,
            mix,
        } => {
            let max_frames = (sr as usize * 5).max(1);
            let delay = state
                .delay
                .get_or_insert_with(|| DelayState::new(max_frames));
            let delay_frames = ((time.clamp(0.001, 5.0) * sr).round() as usize).clamp(1, max_frames - 1);
            let fb = feedback.clamp(0.0, 0.99);
            let mix = mix.clamp(0.0, 1.0);
            let ring_frames = delay.ring.len() / 2;
            for frame in buf.chunks_exact_mut(2) {
                let read_pos = (delay.write_pos + ring_frames - delay_frames) % ring_frames;
                let dl = delay.ring[read_pos * 2];
                let dr = delay.ring[read_pos * 2 + 1];
                delay.ring[delay.write_pos * 2] = (frame[0] + dl * fb).clamp(-2.0, 2.0);
                delay.ring[delay.write_pos * 2 + 1] = (frame[1] + dr * fb).clamp(-2.0, 2.0);
                delay.write_pos = (delay.write_pos + 1) % ring_frames;
                frame[0] = frame[0] * (1.0 - mix) + dl * mix;
                frame[1] = frame[1] * (1.0 - mix) + dr * mix;
            }
        }
        AudioEffectParams::Lpf2 { cutoff, q } => {
            let fc = cutoff.clamp(10.0, sr * 0.45);
            let q = q.clamp(0.1, 20.0);
            let w0 = std::f32::consts::TAU * fc / sr;
            let (sin_w, cos_w) = w0.sin_cos();
            let alpha = sin_w / (2.0 * q);
            let a0 = 1.0 + alpha;
            let b0 = ((1.0 - cos_w) * 0.5) / a0;
            let b1 = (1.0 - cos_w) / a0;
            let b2 = b0;
            let a1 = (-2.0 * cos_w) / a0;
            let a2 = (1.0 - alpha) / a0;
            state.biquad.process_stereo(b0, b1, b2, a1, a2, buf);
        }
        AudioEffectParams::Hpf2 { cutoff, q } => {
            let fc = cutoff.clamp(10.0, sr * 0.45);
            let q = q.clamp(0.1, 20.0);
            let w0 = std::f32::consts::TAU * fc / sr;
            let (sin_w, cos_w) = w0.sin_cos();
            let alpha = sin_w / (2.0 * q);
            let a0 = 1.0 + alpha;
            let b0 = ((1.0 + cos_w) * 0.5) / a0;
            let b1 = -(1.0 + cos_w) / a0;
            let b2 = b0;
            let a1 = (-2.0 * cos_w) / a0;
            let a2 = (1.0 - alpha) / a0;
            state.biquad.process_stereo(b0, b1, b2, a1, a2, buf);
        }
        AudioEffectParams::Reverb1 { size, damp, mix } => {
            let rev = state.reverb.get_or_insert_with(ReverbState::new);
            let feedback = (size.clamp(0.0, 1.0) * 0.28 + 0.7).min(0.98);
            let damp1 = damp.clamp(0.0, 1.0) * 0.4;
            let damp2 = 1.0 - damp1;
            let mix = mix.clamp(0.0, 1.0);
            for frame in buf.chunks_exact_mut(2) {
                let mono_in = (frame[0] + frame[1]) * 0.015;
                let mut wl = 0.0f32;
                let mut wr = 0.0f32;
                for c in &mut rev.combs_l {
                    wl += c.process(mono_in, feedback, damp1, damp2);
                }
                for c in &mut rev.combs_r {
                    wr += c.process(mono_in, feedback, damp1, damp2);
                }
                for ap in &mut rev.allpass_l {
                    wl = ap.process(wl);
                }
                for ap in &mut rev.allpass_r {
                    wr = ap.process(wr);
                }
                frame[0] = frame[0] * (1.0 - mix) + wl * mix;
                frame[1] = frame[1] * (1.0 - mix) + wr * mix;
            }
        }
        AudioEffectParams::Tremolo {
            rate: lfo_hz,
            intensity,
            offset,
            shape,
        } => {
            let hz = lfo_hz.clamp(0.0, 40.0);
            let depth = intensity.clamp(0.0, 1.0);
            let phase_off = offset.clamp(0.0, 1.0);
            let step = hz / sr;
            let sample_lfo = |p: f32| -> f32 {
                let t = p.rem_euclid(1.0);
                match shape {
                    1 => if t < 0.5 { 1.0 } else { 0.0 },                      // Square
                    2 => 1.0 - (2.0 * t - 1.0).abs(),                           // Triangle
                    3 => t,                                                     // Sawtooth
                    4 => 1.0 - t,                                               // InvSawtooth
                    _ => 0.5 + 0.5 * (t * std::f32::consts::TAU).sin(),         // Sine
                }
            };
            for frame in buf.chunks_exact_mut(2) {
                let gl = 1.0 - depth * (1.0 - sample_lfo(state.tremolo_phase));
                let gr = 1.0 - depth * (1.0 - sample_lfo(state.tremolo_phase + phase_off));
                frame[0] *= gl;
                frame[1] *= gr;
                state.tremolo_phase = (state.tremolo_phase + step).rem_euclid(1.0);
            }
        }
        AudioEffectParams::PeakEq { freq, q, gain } => {
            let fc = freq.clamp(10.0, sr * 0.45);
            let q = q.clamp(0.1, 20.0);
            let a = gain.max(0.001).sqrt();
            let w0 = std::f32::consts::TAU * fc / sr;
            let (sin_w, cos_w) = w0.sin_cos();
            let alpha = sin_w / (2.0 * q);
            let a0 = 1.0 + alpha / a;
            let b0 = (1.0 + alpha * a) / a0;
            let b1 = (-2.0 * cos_w) / a0;
            let b2 = (1.0 - alpha * a) / a0;
            let a1 = (-2.0 * cos_w) / a0;
            let a2 = (1.0 - alpha / a) / a0;
            state.biquad.process_stereo(b0, b1, b2, a1, a2, buf);
        }
        AudioEffectParams::HiShelf { freq, q, gain } => {
            let fc = freq.clamp(10.0, sr * 0.45);
            let q = q.clamp(0.1, 20.0);
            let a = gain.max(0.001).sqrt();
            let w0 = std::f32::consts::TAU * fc / sr;
            let (sin_w, cos_w) = w0.sin_cos();
            let alpha = sin_w / (2.0 * q);
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            let a0 = (a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha;
            let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha) / a0;
            let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w) / a0;
            let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha) / a0;
            let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w) / a0;
            let a2 = ((a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha) / a0;
            state.biquad.process_stereo(b0, b1, b2, a1, a2, buf);
        }
        AudioEffectParams::LoShelf { freq, q, gain } => {
            let fc = freq.clamp(10.0, sr * 0.45);
            let q = q.clamp(0.1, 20.0);
            let a = gain.max(0.001).sqrt();
            let w0 = std::f32::consts::TAU * fc / sr;
            let (sin_w, cos_w) = w0.sin_cos();
            let alpha = sin_w / (2.0 * q);
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            let a0 = (a + 1.0) + (a - 1.0) * cos_w + two_sqrt_a_alpha;
            let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w + two_sqrt_a_alpha) / a0;
            let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w) / a0;
            let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w - two_sqrt_a_alpha) / a0;
            let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w) / a0;
            let a2 = ((a + 1.0) + (a - 1.0) * cos_w - two_sqrt_a_alpha) / a0;
            state.biquad.process_stereo(b0, b1, b2, a1, a2, buf);
        }
    }
}

struct Voice {
    asset: i32,
    group: i32,
    emitter: Option<i32>,
    spatial: Option<([f64; 3], f64, f64, f64)>,
    position: f64,
    gain: f64,
    pitch: f64,
    priority: f64,
    looping: bool,
    loop_start: f64,
    loop_end: f64,
    paused: bool,
    ramp: Option<(f64, f64)>,
    clip: Arc<Clip>,
}

/// A device can pull samples independently of the game loop.
#[derive(Clone, Default)]
pub struct AudioOutput(Arc<Mutex<Mixer>>);

impl AudioOutput {
    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        // A failed host callback must not cause every later audio operation to panic.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Fill interleaved stereo samples at the given device rate.
    pub fn render(&self, rate: u32, out: &mut [f32]) {
        self.mixer().render(rate.max(1), out);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn video_reset(&self, rate: u32, gain: f64, paused: bool) {
        self.mixer().video_audio.reset(rate, gain, paused);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn video_clear(&self) {
        self.mixer().video_audio.clear();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn video_set_paused(&self, paused: bool) {
        self.mixer().video_audio.paused = paused;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn video_set_gain(&self, gain: f64) {
        self.mixer().video_audio.gain = gain.clamp(0.0, 1.0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn video_push_samples(&self, samples: &[f32]) -> bool {
        let mut mixer = self.mixer();
        if mixer.video_audio.samples.len() >= VIDEO_AUDIO_MAX_SAMPLES {
            return false;
        }
        mixer.video_audio.samples.extend(samples.iter().copied());
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct VideoAudioStream {
    samples: std::collections::VecDeque<f32>,
    rate: f64,
    gain: f64,
    paused: bool,
    frac: f64,
    cur_l: f32,
    cur_r: f32,
    has_cur: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for VideoAudioStream {
    fn default() -> Self {
        Self {
            samples: std::collections::VecDeque::new(),
            rate: f64::from(SAMPLE_RATE),
            gain: 1.0,
            paused: true,
            frac: 0.0,
            cur_l: 0.0,
            cur_r: 0.0,
            has_cur: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl VideoAudioStream {
    fn reset(&mut self, rate: u32, gain: f64, paused: bool) {
        self.samples.clear();
        self.rate = f64::from(rate.max(1));
        self.gain = gain.clamp(0.0, 1.0);
        self.paused = paused;
        self.frac = 0.0;
        self.cur_l = 0.0;
        self.cur_r = 0.0;
        self.has_cur = false;
    }

    fn clear(&mut self) {
        self.samples.clear();
        self.paused = true;
        self.frac = 0.0;
        self.cur_l = 0.0;
        self.cur_r = 0.0;
        self.has_cur = false;
    }

    fn is_active(&self) -> bool {
        !self.paused && (self.has_cur || self.samples.len() >= 2)
    }

    fn mix_into(&mut self, device_rate: u32, master: f64, output: &mut [f32]) {
        if self.paused {
            return;
        }
        if !self.has_cur {
            if self.samples.len() < 2 {
                return;
            }
            self.cur_l = self.samples.pop_front().unwrap_or(0.0);
            self.cur_r = self.samples.pop_front().unwrap_or(0.0);
            self.has_cur = true;
        }
        let step = self.rate / f64::from(device_rate.max(1));
        let gain = (self.gain * master) as f32;
        for frame in output.chunks_exact_mut(2) {
            while self.frac >= 1.0 {
                if self.samples.len() < 2 {
                    return;
                }
                self.cur_l = self.samples.pop_front().unwrap_or(0.0);
                self.cur_r = self.samples.pop_front().unwrap_or(0.0);
                self.frac -= 1.0;
            }
            if self.samples.len() >= 2 {
                let next_l = self.samples[0];
                let next_r = self.samples[1];
                let f = self.frac as f32;
                frame[0] += (self.cur_l + (next_l - self.cur_l) * f) * gain;
                frame[1] += (self.cur_r + (next_r - self.cur_r) * f) * gain;
                self.frac += step;
            } else {
                break;
            }
        }
    }
}

struct Mixer {
    voices: BTreeMap<i32, Voice>,
    next_voice: i32,
    maximum_voices: usize,
    master: f64,
    group_gains: BTreeMap<i32, (f64, Option<(f64, f64)>)>,
    emitters: BTreeMap<i32, AudioEmitter>,
    next_emitter: i32,
    buses: BTreeMap<i32, AudioBusRuntime>,
    listener_pos: [f64; 3],
    listener_look: [f64; 3],
    listener_up: [f64; 3],
    falloff_model: i32,
    #[cfg(not(target_arch = "wasm32"))]
    video_audio: VideoAudioStream,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            voices: BTreeMap::new(),
            next_voice: 300_000,
            maximum_voices: 128,
            master: 1.0,
            group_gains: BTreeMap::new(),
            emitters: BTreeMap::new(),
            next_emitter: 1,
            buses: BTreeMap::new(),
            listener_pos: [0.0, 0.0, 0.0],
            listener_look: [0.0, 0.0, 1.0],
            listener_up: [0.0, 1.0, 0.0],
            falloff_model: 0,
            #[cfg(not(target_arch = "wasm32"))]
            video_audio: VideoAudioStream::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct PlaySound {
    pub priority: f64,
    pub looping: bool,
    pub gain: Option<f64>,
    pub offset: Option<f64>,
    pub pitch: Option<f64>,
    pub emitter: Option<i32>,
    pub spatial: Option<([f64; 3], f64, f64, f64)>,
}

pub(crate) struct Audio {
    sounds: Vec<Option<Sound>>,
    groups: HashSet<i32>,
    builtin_group: i32,
    group_names: Vec<Arc<str>>,
    group_paths: Vec<Option<PathBuf>>,
    output: AudioOutput,
    device_driven: bool,
    fraction: f64,
    mixed: Vec<f32>,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            sounds: Vec::new(),
            groups: HashSet::from([0]),
            builtin_group: 0,
            group_names: Vec::new(),
            group_paths: Vec::new(),
            output: AudioOutput::default(),
            device_driven: false,
            fraction: 0.0,
            mixed: Vec::new(),
        }
    }
}

impl Audio {
    pub fn parse(archive: &Archive<'_>, info: &crate::program::GameInfo) -> Result<Self> {
        let blobs = read_blobs(archive)?
            .into_iter()
            .map(SoundBlob::Bytes)
            .collect();
        Self::parse_with_blobs(archive, info, blobs)
    }

    pub fn parse_with_blobs(
        archive: &Archive<'_>,
        info: &crate::program::GameInfo,
        blobs: Vec<SoundBlob>,
    ) -> Result<Self> {
        let builtin_group = i32::from(
            info.header_version[0] == 1
                && info.header_version[1] == 0
                && info.header_version[3] < 1250,
        );
        let mut audio = Self {
            builtin_group,
            groups: HashSet::from([builtin_group]),
            ..Self::default()
        };
        for pointer in archive.list(b"AGRP")? {
            let mut group = archive.at(b"AGRP", pointer)?;
            let name = archive.string(group.pointer()?)?;
            let path = if info.version >= [2024, 14, 0, 0] {
                normalized_asset_path(&archive.string(group.pointer()?)?)
            } else {
                None
            };
            audio.group_names.push(name);
            audio.group_paths.push(path);
        }
        for pointer in archive.list(b"SOND")? {
            let mut sound = archive.at(b"SOND", pointer)?;
            let name = archive.string(sound.pointer()?)?;
            let flags = sound.uint()?;
            let extension = archive.string(sound.pointer()?)?;
            let file = archive.string(sound.pointer()?)?;
            sound.skip(4)?;
            let gain = sound.single()?;
            // The serialized pitch belongs to the old sound resource layout.
            // Modern GameMaker voices default to their original playback rate.
            sound.skip(4)?;
            let group_field = sound.int()?;
            let group = if info.bytecode >= 14 && flags & 0x64 == 0x64 {
                group_field
            } else {
                builtin_group
            };
            let index = sound.int()?;
            let embedded = group != builtin_group || flags & 3 != 0 || info.bytecode <= 13;
            let data = if group == builtin_group && embedded {
                blobs.get(index as usize).cloned()
            } else {
                None
            };
            let path = normalized_asset_path(&file)
                .map(|path| add_audio_extension(path, &extension))
                .or_else(|| {
                    normalized_asset_path(&name).map(|path| add_audio_extension(path, &extension))
                });
            audio.sounds.push(Some(Sound {
                name,
                data,
                path,
                group,
                index,
                gain: sane_gain(gain),
                pitch: 1.0,
                offset: 0.0,
                loop_start: 0.0,
                loop_end: 0.0,
                clip: None,
            }));
        }
        Ok(audio)
    }

    pub fn load_group(&mut self, root: &Path, bundle: &Path, id: i32) -> Result<bool> {
        if self.groups.contains(&id) {
            return Ok(true);
        }
        if id < 0 {
            return Ok(false);
        }
        let name = self
            .group_paths
            .get(id as usize)
            .and_then(Option::as_ref)
            .cloned()
            .unwrap_or_else(|| PathBuf::from(format!("audiogroup{id}.dat")));
        let Some(input) = asset_file(root, bundle, &name) else {
            return Ok(false);
        };
        let blobs = if let Some(streamed) = read_form_audo_ranges_from_vfs(&input)? {
            streamed
        } else {
            let bytes = crate::vfs::read(&input)?;
            read_blobs(&Archive::parse(&bytes)?)?
                .into_iter()
                .map(SoundBlob::Bytes)
                .collect()
        };
        for sound in self
            .sounds
            .iter_mut()
            .flatten()
            .filter(|sound| sound.group == id)
        {
            sound.data = blobs.get(sound.index as usize).cloned();
        }
        self.groups.insert(id);
        Ok(true)
    }

    pub fn unload_group(&mut self, id: i32) -> bool {
        if id == self.builtin_group || !self.groups.remove(&id) {
            return false;
        }
        for sound in self
            .sounds
            .iter_mut()
            .flatten()
            .filter(|sound| sound.group == id)
        {
            sound.clip = None;
            sound.data = None;
        }
        self.output.mixer().voices.retain(|_, voice| {
            self.sounds[voice.asset as usize]
                .as_ref()
                .is_some_and(|sound| sound.group != id)
        });
        true
    }

    pub fn group_loaded(&self, id: i32) -> bool {
        self.groups.contains(&id)
    }

    pub fn group_name(&self, id: i32) -> &str {
        self.group_names
            .get(id as usize)
            .map(Arc::as_ref)
            .unwrap_or("audiogroup_default")
    }

    pub fn group_assets(&self, id: i32) -> Vec<i32> {
        self.sounds
            .iter()
            .enumerate()
            .filter_map(|(idx, s)| s.as_ref().filter(|s| s.group == id).map(|_| idx as i32))
            .collect()
    }

    pub fn set_loop(&mut self, sound: i32, looping: bool) {
        for (&id, voice) in &mut self.output.mixer().voices {
            if id == sound || voice.asset == sound {
                voice.looping = looping;
            }
        }
    }

    pub fn get_loop(&self, sound: i32) -> bool {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|v| v.looping)
            .unwrap_or(false)
    }

    pub fn set_loop_start(&mut self, sound: i32, sec: f64) {
        let sec = sec.max(0.0);
        if let Some(asset) = self.sounds.get_mut(sound as usize).and_then(Option::as_mut) {
            asset.loop_start = sec;
        }
        for (&id, voice) in &mut self.output.mixer().voices {
            if id == sound || voice.asset == sound {
                voice.loop_start = sec * voice.clip.rate;
            }
        }
    }

    pub fn get_loop_start(&self, sound: i32) -> f64 {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|v| v.loop_start / v.clip.rate)
            .or_else(|| {
                self.sounds
                    .get(sound as usize)
                    .and_then(Option::as_ref)
                    .map(|s| s.loop_start)
            })
            .unwrap_or(0.0)
    }

    pub fn set_loop_end(&mut self, sound: i32, sec: f64) {
        let sec = sec.max(0.0);
        if let Some(asset) = self.sounds.get_mut(sound as usize).and_then(Option::as_mut) {
            asset.loop_end = sec;
        }
        for (&id, voice) in &mut self.output.mixer().voices {
            if id == sound || voice.asset == sound {
                voice.loop_end = sec * voice.clip.rate;
            }
        }
    }

    pub fn get_loop_end(&self, sound: i32) -> f64 {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|v| v.loop_end / v.clip.rate)
            .or_else(|| {
                self.sounds
                    .get(sound as usize)
                    .and_then(Option::as_ref)
                    .map(|s| s.loop_end)
            })
            .unwrap_or(0.0)
    }

    pub fn set_group_gain(&mut self, group: i32, gain: f64, duration_ms: f64) {
        let target = sane_gain(gain);
        let mut mixer = self.output.mixer();
        let entry = mixer.group_gains.entry(group).or_insert((1.0, None));
        if duration_ms > 0.0 && duration_ms.is_finite() {
            entry.1 = Some((target, duration_ms / 1000.0));
        } else {
            entry.0 = target;
            entry.1 = None;
        }
    }

    pub fn group_gain(&self, group: i32) -> f64 {
        self.output
            .mixer()
            .group_gains
            .get(&group)
            .map(|&(g, _)| g)
            .unwrap_or(1.0)
    }

    pub fn emitter_create(&mut self) -> i32 {
        let mut mixer = self.output.mixer();
        let id = mixer.next_emitter;
        mixer.next_emitter = id.saturating_add(1);
        mixer.emitters.insert(id, AudioEmitter::default());
        id
    }

    pub fn emitter_exists(&self, id: i32) -> bool {
        self.output.mixer().emitters.contains_key(&id)
    }

    pub fn emitter_free(&mut self, id: i32) {
        let mut mixer = self.output.mixer();
        mixer.emitters.remove(&id);
        mixer.voices.retain(|_, voice| voice.emitter != Some(id));
    }

    pub fn emitter_position(&mut self, id: i32, x: f64, y: f64, z: f64) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&id) {
            em.position = [x, y, z];
        }
    }

    pub fn emitter_velocity(&mut self, id: i32, vx: f64, vy: f64, vz: f64) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&id) {
            em.velocity = [vx, vy, vz];
        }
    }

    pub fn emitter_falloff(&mut self, id: i32, ref_dist: f64, max_dist: f64, factor: f64) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&id) {
            em.falloff_ref = ref_dist.max(0.0);
            em.falloff_max = max_dist.max(0.0);
            em.falloff_factor = factor.max(0.0);
        }
    }

    pub fn emitter_gain(&mut self, id: i32, gain: f64) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&id) {
            em.gain = sane_gain(gain);
        }
    }

    pub fn emitter_pitch(&mut self, id: i32, pitch: f64) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&id) {
            em.pitch = sane_pitch(pitch);
        }
    }

    pub fn emitter_get_gain(&self, id: i32) -> f64 {
        self.output
            .mixer()
            .emitters
            .get(&id)
            .map(|e| e.gain)
            .unwrap_or(0.0)
    }

    pub fn emitter_get_pitch(&self, id: i32) -> f64 {
        self.output
            .mixer()
            .emitters
            .get(&id)
            .map(|e| e.pitch)
            .unwrap_or(1.0)
    }

    pub fn emitter_get_pos(&self, id: i32) -> [f64; 3] {
        self.output
            .mixer()
            .emitters
            .get(&id)
            .map(|e| e.position)
            .unwrap_or([0.0; 3])
    }

    pub fn emitter_set_bus(&mut self, emitter_id: i32, bus_id: i32) {
        if let Some(em) = self.output.mixer().emitters.get_mut(&emitter_id) {
            em.bus = bus_id.max(0);
        }
    }

    pub fn emitter_get_bus(&self, emitter_id: i32) -> i32 {
        self.output
            .mixer()
            .emitters
            .get(&emitter_id)
            .map(|e| e.bus)
            .unwrap_or(0)
    }

    pub fn bus_emitters(&self, bus_id: i32) -> Vec<i32> {
        self.output
            .mixer()
            .emitters
            .iter()
            .filter_map(|(&eid, em)| (em.bus == bus_id).then_some(eid))
            .collect()
    }

    pub fn bus_clear_emitters(&mut self, bus_id: i32) {
        for em in self.output.mixer().emitters.values_mut() {
            if em.bus == bus_id {
                em.bus = 0;
            }
        }
    }

    pub fn sync_bus(&mut self, bus_id: i32, config: AudioBusConfig) {
        let mut mixer = self.output.mixer();
        let entry = mixer.buses.entry(bus_id).or_default();
        entry.config = config;
    }

    pub fn set_listener_position(&mut self, x: f64, y: f64, z: f64) {
        self.output.mixer().listener_pos = [x, y, z];
    }

    pub fn set_listener_orientation(&mut self, lx: f64, ly: f64, lz: f64, ux: f64, uy: f64, uz: f64) {
        let mut mixer = self.output.mixer();
        mixer.listener_look = [lx, ly, lz];
        mixer.listener_up = [ux, uy, uz];
    }

    pub fn set_falloff_model(&mut self, model: i32) {
        self.output.mixer().falloff_model = model;
    }

    pub fn stop_group(&mut self, group_id: i32) {
        self.output.mixer().voices.retain(|_, voice| {
            self.sounds
                .get(voice.asset as usize)
                .and_then(Option::as_ref)
                .is_some_and(|s| s.group != group_id)
        });
    }

    pub fn name(&self, id: i32) -> &str {
        self.sounds
            .get(id as usize)
            .and_then(Option::as_ref)
            .map(|sound| sound.name.as_ref())
            .unwrap_or_default()
    }

    pub fn sound_asset(&self, id: i32) -> i32 {
        if let Some(voice) = self.output.mixer().voices.get(&id) {
            return voice.asset;
        }
        if self.sounds.get(id as usize).is_some_and(Option::is_some) {
            id
        } else {
            -1
        }
    }

    pub fn create_stream(&mut self, path: PathBuf) -> Result<i32> {
        let clip = match crate::vfs::read(&path) {
            Ok(bytes) => match decode(&bytes) {
                Ok(clip) => Arc::new(clip),
                Err(err) => {
                    eprintln!("gmvm: warning: failed to decode {}: {err}", path.display());
                    return Ok(-1);
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(-1),
            Err(err) => return Err(err.into()),
        };
        self.evict_inactive_clips();
        let id = self.sounds.len() as i32;
        self.sounds.push(Some(Sound {
            name: Arc::from(
                path.file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or(""),
            ),
            data: None,
            path: Some(path),
            group: self.builtin_group,
            index: -1,
            gain: 1.0,
            pitch: 1.0,
            offset: 0.0,
            loop_start: 0.0,
            loop_end: 0.0,
            clip: Some(clip),
        }));
        Ok(id)
    }

    pub fn destroy_stream(&mut self, id: i32) -> bool {
        if let Some(sound) = self.sounds.get_mut(id as usize) {
            if let Some(item) = sound.as_ref().filter(|sound| {
                sound.index == -1
                    && sound.group == self.builtin_group
                    && sound.data.is_none()
            }) {
                if item.clip.is_some() || item.path.is_some() {
                    *sound = None;
                    self.stop(id);
                    return true;
                }
            }
        }
        false
    }

    /// Free decoded PCM clips of sounds that have no active playing voices whenever
    /// decoded audio RAM exceeds `MAX_CACHED_CLIP_BYTES` (24 MiB), keeping Xbox 360 RAM bounded!
    fn evict_inactive_clips(&mut self) {
        let total: usize = self
            .sounds
            .iter()
            .flatten()
            .filter_map(|s| s.clip.as_ref().map(|c| c.byte_len()))
            .sum();
        if total <= MAX_CACHED_CLIP_BYTES {
            return;
        }
        let active_assets: HashSet<i32> = self
            .output
            .mixer()
            .voices
            .values()
            .map(|v| v.asset)
            .collect();
        let mut remaining = total;
        for (idx, slot) in self.sounds.iter_mut().enumerate() {
            if remaining <= MAX_CACHED_CLIP_BYTES / 2 {
                break;
            }
            if active_assets.contains(&(idx as i32)) {
                continue;
            }
            if let Some(sound) = slot.as_mut() {
                if (sound.data.is_some() || sound.path.is_some()) && sound.clip.is_some() {
                    if let Some(old) = sound.clip.take() {
                        remaining = remaining.saturating_sub(old.byte_len());
                    }
                }
            }
        }
    }

    pub fn exists(&self, id: i32) -> bool {
        self.sounds.get(id as usize).is_some_and(Option::is_some)
            || self.output.mixer().voices.contains_key(&id)
    }

    fn loaded_sound(&mut self, root: &Path, bundle: &Path, asset: i32) -> Result<Option<&mut Sound>> {
        let Some(group) = self
            .sounds
            .get(asset as usize)
            .and_then(Option::as_ref)
            .map(|sound| sound.group)
        else {
            return Ok(None);
        };
        if group != self.builtin_group {
            self.load_group(root, bundle, group)?;
        }
        let needs_decode = self.sounds[asset as usize]
            .as_ref()
            .is_some_and(|s| s.clip.is_none());
        if needs_decode {
            self.evict_inactive_clips();
        }
        let sound = self.sounds[asset as usize].as_mut().unwrap();
        if sound.clip.is_none() {
            let clip = if let Some(blob) = &sound.data {
                match blob {
                    SoundBlob::Bytes(bytes) => decode(bytes)?,
                    SoundBlob::VfsRange { path, offset, len } => {
                        let mut raw = vec![0u8; *len];
                        let got = crate::vfs::read_range(path.as_ref(), *offset, &mut raw)
                            .map_err(|e| Error::new(format!("stream audio {}: {e}", path)))?;
                        raw.truncate(got);
                        decode(&raw)?
                    }
                }
            } else {
                let mut candidates = sound.path.iter().cloned().chain([
                    PathBuf::from(format!("{}.ogg", sound.name)),
                    PathBuf::from(format!("{}.wav", sound.name)),
                ]);
                let Some(path) = candidates.find_map(|name| asset_file(root, bundle, &name)) else {
                    return Ok(None);
                };
                decode(&crate::vfs::read(path)?)?
            };
            sound.clip = Some(Arc::new(clip));
        }
        Ok(Some(sound))
    }

    pub fn start(
        &mut self,
        root: &Path,
        bundle: &Path,
        asset: i32,
        options: PlaySound,
    ) -> Result<i32> {
        if self.output.mixer().maximum_voices == 0
            || !self.sounds.get(asset as usize).is_some_and(Option::is_some)
        {
            return Ok(-1);
        }
        // File I/O and decoding happen outside the real-time mixer lock.
        let Some(sound) = self.loaded_sound(root, bundle, asset)? else {
            return Ok(-1);
        };
        let clip = sound.clip.as_ref().unwrap().clone();
        let voice = Voice {
            asset,
            group: sound.group,
            emitter: options.emitter,
            spatial: options.spatial,
            position: options.offset.unwrap_or(sound.offset).max(0.0) * clip.rate,
            gain: sane_gain(options.gain.unwrap_or(sound.gain)),
            pitch: sane_pitch(options.pitch.unwrap_or(sound.pitch)),
            priority: options.priority,
            looping: options.looping,
            loop_start: sound.loop_start * clip.rate,
            loop_end: sound.loop_end * clip.rate,
            paused: false,
            ramp: None,
            clip,
        };
        let mut mixer = self.output.mixer();
        if mixer.voices.len() >= mixer.maximum_voices {
            let Some((&id, lowest)) = mixer
                .voices
                .iter()
                .min_by(|a, b| a.1.priority.total_cmp(&b.1.priority))
            else {
                return Ok(-1);
            };
            if lowest.priority > options.priority {
                return Ok(-1);
            }
            mixer.voices.remove(&id);
        }
        let id = mixer.next_voice;
        mixer.next_voice = mixer
            .next_voice
            .checked_add(1)
            .ok_or_else(|| Error::new("audio voice id limit exceeded"))?;
        mixer.voices.insert(id, voice);
        Ok(id)
    }

    pub fn channel_count(&mut self, channels: i32) {
        let mut mixer = self.output.mixer();
        mixer.maximum_voices = channels.clamp(0, 1024) as usize;
        while mixer.voices.len() > mixer.maximum_voices {
            let lowest = mixer
                .voices
                .iter()
                .min_by(|a, b| a.1.priority.total_cmp(&b.1.priority))
                .map(|(&id, _)| id)
                .unwrap();
            mixer.voices.remove(&lowest);
        }
    }

    pub fn stop(&mut self, sound: i32) {
        self.output
            .mixer()
            .voices
            .retain(|&id, voice| id != sound && voice.asset != sound);
    }

    pub fn clear(&mut self) {
        self.output.mixer().voices.clear();
    }

    pub fn pause(&mut self, sound: Option<i32>, paused: bool) {
        for (&id, voice) in &mut self.output.mixer().voices {
            if sound.is_none_or(|sound| id == sound || voice.asset == sound) {
                voice.paused = paused;
            }
        }
    }

    pub fn is_paused(&self, sound: i32) -> bool {
        self.output
            .mixer()
            .voices
            .iter()
            .any(|(&id, voice)| (id == sound || voice.asset == sound) && voice.paused)
    }

    pub fn is_playing(&self, sound: i32) -> bool {
        self.output
            .mixer()
            .voices
            .iter()
            .any(|(&id, voice)| (id == sound || voice.asset == sound) && !voice.paused)
    }

    pub fn set_master_gain(&mut self, gain: f64) {
        self.output.mixer().master = sane_gain(gain);
    }

    pub fn master_gain(&self) -> f64 {
        self.output.mixer().master
    }

    pub fn gain(&mut self, sound: i32, gain: f64, duration_ms: f64) {
        let gain = sane_gain(gain);
        if let Some(asset) = self.sounds.get_mut(sound as usize).and_then(Option::as_mut) {
            asset.gain = gain;
        }
        for (&id, voice) in &mut self.output.mixer().voices {
            if id == sound || voice.asset == sound {
                if duration_ms > 0.0 && duration_ms.is_finite() {
                    voice.ramp = Some((gain, duration_ms / 1000.0));
                } else {
                    voice.gain = gain;
                    voice.ramp = None;
                }
            }
        }
    }

    pub fn sound_gain(&self, sound: i32) -> f64 {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|voice| voice.gain)
            .or_else(|| {
                self.sounds
                    .get(sound as usize)
                    .and_then(Option::as_ref)
                    .map(|asset| asset.gain)
            })
            .unwrap_or(0.0)
    }

    pub fn pitch(&mut self, sound: i32, pitch: f64) {
        let pitch = sane_pitch(pitch);
        if let Some(asset) = self.sounds.get_mut(sound as usize).and_then(Option::as_mut) {
            asset.pitch = pitch;
        }
        for (&id, voice) in &mut self.output.mixer().voices {
            if id == sound || voice.asset == sound {
                voice.pitch = pitch;
            }
        }
    }

    pub fn sound_pitch(&self, sound: i32) -> f64 {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|voice| voice.pitch)
            .or_else(|| {
                self.sounds
                    .get(sound as usize)
                    .and_then(Option::as_ref)
                    .map(|asset| asset.pitch)
            })
            .unwrap_or(0.0)
    }

    pub fn track_length(&mut self, root: &Path, bundle: &Path, id: i32) -> Result<f64> {
        if let Some(voice) = self.output.mixer().voices.get(&id) {
            return Ok(voice.clip.frames() as f64 / voice.clip.rate);
        }
        if !self.sounds.get(id as usize).is_some_and(Option::is_some) {
            return Ok(-1.0);
        }
        let Some(sound) = self.loaded_sound(root, bundle, id)? else {
            return Ok(-1.0);
        };
        let clip = sound.clip.as_ref().unwrap();
        Ok(clip.frames() as f64 / clip.rate)
    }

    pub fn track_position(&self, sound: i32) -> f64 {
        self.output
            .mixer()
            .voices
            .get(&sound)
            .map(|voice| voice.position / voice.clip.rate)
            .or_else(|| {
                self.sounds
                    .get(sound as usize)
                    .and_then(Option::as_ref)
                    .map(|asset| asset.offset)
            })
            .unwrap_or(0.0)
    }

    pub fn seek(&mut self, sound: i32, seconds: f64) {
        let seconds = seconds.max(0.0);
        if let Some(asset) = self.sounds.get_mut(sound as usize).and_then(Option::as_mut) {
            asset.offset = seconds;
        } else if let Some(voice) = self.output.mixer().voices.get_mut(&sound) {
            voice.position = (seconds * voice.clip.rate).min(voice.clip.frames() as f64);
        }
    }

    pub fn mix_frame(&mut self, fps: f64) {
        if self.device_driven {
            return;
        }
        let length = f64::from(SAMPLE_RATE) / fps + self.fraction;
        let samples = length.floor() as usize;
        self.fraction = length.fract();
        self.mixed.resize(samples * 2, 0.0);
        self.output.render(SAMPLE_RATE, &mut self.mixed);
    }

    pub fn mixed(&self) -> &[f32] {
        &self.mixed
    }

    pub fn output(&self) -> AudioOutput {
        self.output.clone()
    }

    pub fn use_device_clock(&mut self) {
        self.device_driven = true;
        self.mixed.clear();
    }

    pub fn handoff_device(&self, next: &mut Audio) {
        if self.device_driven {
            let state = std::mem::take(&mut *next.output.mixer());
            *self.output.mixer() = state;
            next.output = self.output.clone();
            next.use_device_clock();
        }
    }
}

impl Mixer {
    fn spatial_gains(&self, pos: [f64; 3], ref_d: f64, max_d: f64, factor: f64) -> (f64, f64) {
        let dx = pos[0] - self.listener_pos[0];
        let dy = pos[1] - self.listener_pos[1];
        let dz = pos[2] - self.listener_pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let atten = if self.falloff_model == 0 || max_d <= 0.0 || factor <= 0.0 {
            1.0
        } else {
            let ref_d = ref_d.max(1e-6);
            match self.falloff_model {
                // audio_falloff_inverse_distance / clamped
                1 | 2 => {
                    let d = if self.falloff_model == 2 {
                        dist.clamp(ref_d, max_d.max(ref_d))
                    } else {
                        dist.max(ref_d)
                    };
                    ref_d / (ref_d + factor * (d - ref_d))
                }
                // audio_falloff_linear_distance / clamped
                3 | 4 => {
                    let span = (max_d - ref_d).max(1e-6);
                    let d = if self.falloff_model == 4 {
                        dist.clamp(ref_d, max_d.max(ref_d))
                    } else {
                        dist.max(ref_d)
                    };
                    (1.0 - factor * (d - ref_d) / span).clamp(0.0, 1.0)
                }
                // audio_falloff_exponent_distance / clamped
                5 | 6 => {
                    let d = if self.falloff_model == 6 {
                        dist.clamp(ref_d, max_d.max(ref_d))
                    } else {
                        dist.max(ref_d)
                    };
                    (d / ref_d).powf(-factor).clamp(0.0, 1.0)
                }
                _ => 1.0,
            }
        };
        if dist < 1e-6 {
            return (atten, atten);
        }
        // Subtle stereo panning along X axis relative to listener
        let pan = (dx / dist).clamp(-1.0, 1.0);
        let left = ((1.0 - pan) * 0.5).sqrt().clamp(0.0, 1.0) * std::f64::consts::SQRT_2;
        let right = ((1.0 + pan) * 0.5).sqrt().clamp(0.0, 1.0) * std::f64::consts::SQRT_2;
        (atten * left.min(1.0), atten * right.min(1.0))
    }

    fn render(&mut self, rate: u32, output: &mut [f32]) {
        output.fill(0.0);
        let seconds = 1.0 / f64::from(rate);
        let block_sec = (output.len() / 2) as f64 * seconds;
        for (gain, ramp) in self.group_gains.values_mut() {
            if let Some((to, remaining)) = *ramp {
                *gain += (to - *gain) * (block_sec / remaining).min(1.0);
                *ramp = (remaining > block_sec).then_some((to, remaining - block_sec));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let has_video_audio = self.video_audio.is_active();
        #[cfg(target_arch = "wasm32")]
        let has_video_audio = false;
        let any_bus_dsp = self.buses.values().any(AudioBusRuntime::is_active);
        if self.voices.is_empty() && !has_video_audio && !any_bus_dsp {
            return;
        }
        let master = self.master;
        let group_gains = &self.group_gains;
        let emitters = &self.emitters;
        let spatial_params: Vec<(i32, i32, f64, f64, f64, f64)> = self
            .voices
            .iter()
            .map(|(&id, v)| {
                let g_gain = group_gains.get(&v.group).map(|&(g, _)| g).unwrap_or(1.0);
                let (bus_id, e_gain, e_pitch, (gl, gr)) = if let Some(eid) = v.emitter {
                    if let Some(em) = emitters.get(&eid) {
                        let pan = if em.position != self.listener_pos {
                            self.spatial_gains(em.position, em.falloff_ref, em.falloff_max, em.falloff_factor)
                        } else {
                            (1.0, 1.0)
                        };
                        (em.bus, em.gain, em.pitch, pan)
                    } else {
                        (0, 1.0, 1.0, (1.0, 1.0))
                    }
                } else if let Some((pos, r, m, f)) = v.spatial {
                    (0, 1.0, 1.0, self.spatial_gains(pos, r, m, f))
                } else {
                    (0, 1.0, 1.0, (1.0, 1.0))
                };
                (id, bus_id, g_gain * e_gain, e_pitch, gl, gr)
            })
            .collect();

        // Prepare per-bus scratch buffers only for active non-main buses.
        let mut active_user_buses: Vec<i32> = Vec::new();
        if any_bus_dsp {
            for (&bid, bus) in &mut self.buses {
                if bid > 0 && bus.is_active() {
                    bus.scratch.resize(output.len(), 0.0);
                    bus.scratch.fill(0.0);
                    active_user_buses.push(bid);
                }
            }
        }

        let mut param_idx = 0usize;
        let buses = &mut self.buses;
        self.voices.retain(|_, voice| {
            let (_, bus_id, extra_gain, extra_pitch, pan_l, pan_r) = spatial_params[param_idx];
            param_idx += 1;
            let count = voice.clip.frames();
            if count == 0 {
                return false;
            }
            if voice.paused {
                return true;
            }
            let target_buf: &mut [f32] = if bus_id > 0 && active_user_buses.contains(&bus_id) {
                &mut buses.get_mut(&bus_id).unwrap().scratch
            } else {
                output
            };
            let count_f = count as f64;
            let raw_loop_end =
                if voice.looping && voice.loop_end > voice.loop_start && voice.loop_end < count_f {
                    voice.loop_end
                } else {
                    count_f
                };
            let loop_end_f = if (raw_loop_end - raw_loop_end.round()).abs() < 1e-9 {
                raw_loop_end.round().clamp(1.0, count_f)
            } else {
                raw_loop_end
            };
            let loop_start_f = if voice.looping && voice.loop_start < loop_end_f {
                voice.loop_start
            } else {
                0.0
            };
            let loop_span = (loop_end_f - loop_start_f).max(1.0);
            let loop_start_idx = (loop_start_f as usize).min(count - 1);
            let next_limit = if voice.looping {
                ((loop_end_f - 1e-9).ceil().max(1.0) as usize).min(count)
            } else {
                count
            };
            let step = voice.pitch * extra_pitch * voice.clip.rate * seconds;
            let channels = voice.clip.channels;
            let samples = &voice.clip.samples;
            if voice.ramp.is_none() {
                let base_gain = voice.gain * master * extra_gain;
                let gain_l = (base_gain * pan_l) as f32 * INV_I16_SCALE;
                let gain_r = (base_gain * pan_r) as f32 * INV_I16_SCALE;
                if channels == 2 {
                    for frame in target_buf.chunks_exact_mut(2) {
                        if voice.position >= loop_end_f {
                            if voice.looping {
                                voice.position =
                                    loop_start_f + (voice.position - loop_start_f) % loop_span;
                            } else {
                                return false;
                            }
                        }
                        let start = (voice.position as usize).min(next_limit - 1);
                        let next = next_sample_index(
                            start,
                            next_limit,
                            voice.looping,
                            loop_start_idx,
                        );
                        let frac = voice.position.fract() as f32;
                        let s0 = start * 2;
                        let s1 = next * 2;
                        let a0 = f32::from(samples[s0]);
                        let a1 = f32::from(samples[s0 + 1]);
                        frame[0] += (a0 + (f32::from(samples[s1]) - a0) * frac) * gain_l;
                        frame[1] += (a1 + (f32::from(samples[s1 + 1]) - a1) * frac) * gain_r;
                        voice.position += step;
                    }
                } else {
                    for frame in target_buf.chunks_exact_mut(2) {
                        if voice.position >= loop_end_f {
                            if voice.looping {
                                voice.position =
                                    loop_start_f + (voice.position - loop_start_f) % loop_span;
                            } else {
                                return false;
                            }
                        }
                        let start = (voice.position as usize).min(next_limit - 1);
                        let next = next_sample_index(
                            start,
                            next_limit,
                            voice.looping,
                            loop_start_idx,
                        );
                        let frac = voice.position.fract() as f32;
                        let a = f32::from(samples[start]);
                        let v = a + (f32::from(samples[next]) - a) * frac;
                        frame[0] += v * gain_l;
                        frame[1] += v * gain_r;
                        voice.position += step;
                    }
                }
            } else {
                for frame in target_buf.chunks_exact_mut(2) {
                    if voice.position >= loop_end_f {
                        if voice.looping {
                            voice.position =
                                loop_start_f + (voice.position - loop_start_f) % loop_span;
                        } else {
                            return false;
                        }
                    }
                    let start = (voice.position as usize).min(next_limit - 1);
                    let next = next_sample_index(
                        start,
                        next_limit,
                        voice.looping,
                        loop_start_idx,
                    );
                    let interpolation = voice.position.fract() as f32;
                    if let Some((to, remaining)) = voice.ramp {
                        voice.gain += (to - voice.gain) * (seconds / remaining).min(1.0);
                        voice.ramp = (remaining > seconds).then_some((to, remaining - seconds));
                    }
                    let base_gain = voice.gain * master * extra_gain;
                    let gain_l = (base_gain * pan_l) as f32 * INV_I16_SCALE;
                    let gain_r = (base_gain * pan_r) as f32 * INV_I16_SCALE;
                    if channels == 2 {
                        let s0 = start * 2;
                        let s1 = next * 2;
                        let a0 = f32::from(samples[s0]);
                        let a1 = f32::from(samples[s0 + 1]);
                        frame[0] += (a0 + (f32::from(samples[s1]) - a0) * interpolation) * gain_l;
                        frame[1] += (a1 + (f32::from(samples[s1 + 1]) - a1) * interpolation) * gain_r;
                    } else {
                        let a = f32::from(samples[start]);
                        let v = a + (f32::from(samples[next]) - a) * interpolation;
                        frame[0] += v * gain_l;
                        frame[1] += v * gain_r;
                    }
                    voice.position += step;
                }
            }
            voice.looping || voice.position < count_f
        });
        // Process user bus DSP chains and sum into the main mix.
        for bid in active_user_buses {
            if let Some(bus) = self.buses.get_mut(&bid) {
                let mut scratch = std::mem::take(&mut bus.scratch);
                bus.process(rate, &mut scratch);
                for (dst, &src) in output.iter_mut().zip(scratch.iter()) {
                    *dst += src;
                }
                bus.scratch = scratch;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if has_video_audio {
            self.video_audio.mix_into(rate, master, output);
        }
        // Process main bus (id 0) DSP chain if active.
        if let Some(main_bus) = self.buses.get_mut(&0) {
            if main_bus.is_active() {
                main_bus.process(rate, output);
            }
        }
        for sample in output {
            *sample = if sample.is_nan() {
                0.0
            } else {
                sample.clamp(-1.0, 1.0)
            };
        }
    }
}

#[inline(always)]
fn next_sample_index(
    start: usize,
    next_limit: usize,
    looping: bool,
    loop_start_idx: usize,
) -> usize {
    if start + 1 < next_limit {
        start + 1
    } else if looping {
        loop_start_idx
    } else {
        start
    }
}

fn sane_gain(value: f64) -> f64 {
    if value.is_finite() {
        // GameMaker's OpenAL backend clamps source/group/master gains to AL_MAX_GAIN (1.0).
        // Scripts like DELTARUNE Ch4's `snd_play(snd_playablebell, 100, 0.2)` rely on this
        // clamp; allowing unbounded gains turns moderate clips into hard-clipped square waves.
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sane_pitch(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.01, 64.0)
    } else {
        1.0
    }
}

fn normalized_asset_path(name: &str) -> Option<PathBuf> {
    (!name.is_empty()).then(|| PathBuf::from(name.replace('\\', "/")))
}

fn asset_file(root: &Path, bundle: &Path, name: &Path) -> Option<PathBuf> {
    let mut candidates = [
        root.join(name),
        bundle.join(name),
        root.join("mus").join(name),
        bundle.join("mus").join(name),
    ];
    for path in &mut candidates {
        if let Ok(canon) = crate::vfs::canonicalize(&path) {
            if canon.starts_with(bundle) && crate::vfs::is_file(&canon) {
                return Some(canon);
            }
        }
    }
    None
}

/// Index all `AUDO` sound blobs in a VFS `FORM` file (`data.win` or `audiogroup*.dat`)
/// as lightweight `(path, offset, len)` stream descriptors without loading the audio bytes into RAM!
pub(crate) fn read_audo_ranges_from_vfs(
    path: &Path,
    audo_data_start: u64,
    audo_data_end: u64,
) -> Result<Vec<SoundBlob>> {
    let norm: Arc<str> = Arc::from(crate::vfs::normalize(path));
    if audo_data_end <= audo_data_start + 4 {
        return Ok(Vec::new());
    }
    let mut hdr = [0u8; 4];
    let got = crate::vfs::read_range(norm.as_ref(), audo_data_start, &mut hdr)
        .map_err(|e| Error::new(format!("read AUDO count in {norm}: {e}")))?;
    if got < 4 {
        return Err(Error::new("truncated AUDO count"));
    }
    let count = u32::from_le_bytes(hdr) as usize;
    let table_bytes = count.saturating_mul(4);
    if audo_data_start + 4 + (table_bytes as u64) > audo_data_end {
        return Err(Error::new("AUDO pointer table exceeds chunk"));
    }
    let mut ptr_buf = vec![0u8; table_bytes];
    let got = crate::vfs::read_range(norm.as_ref(), audo_data_start + 4, &mut ptr_buf)
        .map_err(|e| Error::new(format!("read AUDO pointers in {norm}: {e}")))?;
    if got < table_bytes {
        return Err(Error::new("truncated AUDO pointer table"));
    }
    let mut out = Vec::with_capacity(count);
    for chunk in ptr_buf.chunks_exact(4) {
        let ptr = u32::from_le_bytes(chunk.try_into().unwrap()) as u64;
        if ptr < audo_data_start || ptr + 4 > audo_data_end {
            return Err(Error::new(format!("AUDO blob pointer {ptr:#x} out of range")));
        }
        let mut len_buf = [0u8; 4];
        let n = crate::vfs::read_range(norm.as_ref(), ptr, &mut len_buf)
            .map_err(|e| Error::new(format!("read AUDO entry length in {norm}: {e}")))?;
        if n < 4 {
            return Err(Error::new("truncated AUDO entry length"));
        }
        let len = u32::from_le_bytes(len_buf) as usize;
        let data_off = ptr + 4;
        if data_off + (len as u64) > audo_data_end {
            return Err(Error::new("AUDO entry exceeds chunk"));
        }
        out.push(SoundBlob::VfsRange {
            path: Arc::clone(&norm),
            offset: data_off,
            len,
        });
    }
    Ok(out)
}

/// Walk a `FORM` archive (`audiogroup*.dat`) via tiny range reads and index its `AUDO` chunk lazily.
pub(crate) fn read_form_audo_ranges_from_vfs(path: &Path) -> Result<Option<Vec<SoundBlob>>> {
    let mut hdr = [0u8; 8];
    if crate::vfs::read_range(path, 0, &mut hdr).unwrap_or(0) < 8 || &hdr[0..4] != b"FORM" {
        return Ok(None);
    }
    let form_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
    let form_end = 8u64.saturating_add(form_len);
    let mut pos = 8u64;
    while pos + 8 <= form_end {
        let mut chdr = [0u8; 8];
        if crate::vfs::read_range(path, pos, &mut chdr).unwrap_or(0) < 8 {
            break;
        }
        let tag = [chdr[0], chdr[1], chdr[2], chdr[3]];
        let len = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as u64;
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(len);
        if &tag == b"AUDO" {
            return Ok(Some(read_audo_ranges_from_vfs(path, data_start, data_end)?));
        }
        pos = data_end;
    }
    Ok(None)
}

fn add_audio_extension(path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_some() {
        return path;
    }
    let extension = extension.trim_start_matches('.');
    if extension.eq_ignore_ascii_case("wav") || extension.eq_ignore_ascii_case("ogg") {
        path.with_extension(extension)
    } else {
        path.with_extension("ogg")
    }
}

fn read_blobs(archive: &Archive<'_>) -> Result<Vec<Arc<[u8]>>> {
    archive
        .list(b"AUDO")?
        .into_iter()
        .map(|pointer| {
            let mut reader = archive.at(b"AUDO", pointer)?;
            let length = reader.uint()? as usize;
            Ok(Arc::from(reader.take(length)?))
        })
        .collect()
}


#[cfg(not(any(target_arch = "wasm32", target_os = "none")))]
fn decode_ogg_via_ffmpeg(bytes: &[u8]) -> Option<(u32, usize, Vec<f32>)> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "f32le",
            "-ac",
            "2",
            "-ar",
            "44100",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = bytes.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let output = child.wait_with_output().ok()?;
    let _ = writer.join();
    if !output.status.success() || output.stdout.len() < 8 {
        return None;
    }
    let sample_count = (output.stdout.len() / 4) & !1;
    if sample_count == 0 || sample_count > MAX_AUDIO_SAMPLES {
        return None;
    }
    let mut samples = Vec::with_capacity(sample_count);
    for chunk in output.stdout[..sample_count * 4].chunks_exact(4) {
        samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some((SAMPLE_RATE, 2, samples))
}

#[cfg(any(target_arch = "wasm32", target_os = "none"))]
fn decode_ogg_via_ffmpeg(_bytes: &[u8]) -> Option<(u32, usize, Vec<f32>)> {
    None
}

#[cfg(target_os = "none")]
fn decode_ogg_vorbis(
    bytes: &[u8],
    audio_error: &dyn Fn(&dyn crate::std::fmt::Display) -> Error,
) -> Result<(u32, usize, Vec<i16>)> {
    use crate::vorbis_nostd::{OggStreamReader, VorbisError};
    let mut reader = OggStreamReader::new(Cursor::new(bytes)).map_err(|err| audio_error(&err))?;
    let rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels as usize;
    let mut samples: Vec<i16> = Vec::new();
    let mut consecutive_bad = 0usize;
    let mut fatal_err: Option<VorbisError> = None;

    loop {
        match reader.read_dec_packet_itl() {
            Ok(Some(packet)) => {
                consecutive_bad = 0;
                if samples.len() + packet.len() > MAX_AUDIO_SAMPLES {
                    break;
                }
                samples.extend_from_slice(&packet);
            }
            Ok(None) => break,
            Err(VorbisError::BadAudio(_)) => {
                consecutive_bad += 1;
                if consecutive_bad >= 256 {
                    break;
                }
            }
            Err(err) => {
                fatal_err = Some(err);
                break;
            }
        }
    }
    if !samples.is_empty() {
        return Ok((rate, channels, samples));
    }
    if let Some(err) = fatal_err {
        return Err(audio_error(&err));
    }
    Err(Error::new(
        "audio decoding failed: Vorbis bitstream audio decode problem",
    ))
}

#[cfg(not(target_os = "none"))]
fn decode_ogg_vorbis(
    bytes: &[u8],
    audio_error: &dyn Fn(&dyn std::fmt::Display) -> Error,
) -> Result<(u32, usize, Vec<i16>)> {
    let mut reader = match lewton::inside_ogg::OggStreamReader::new(Cursor::new(bytes)) {
        Ok(reader) => reader,
        Err(err) => {
            if let Some((sr, ch, f32s)) = decode_ogg_via_ffmpeg(bytes) {
                let pcm = f32s
                    .into_iter()
                    .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                    .collect();
                return Ok((sr, ch, pcm));
            }
            return Err(audio_error(&err));
        }
    };
    let rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels as usize;
    let mut samples: Vec<i16> = Vec::new();
    let mut bad_packets = 0usize;
    let mut consecutive_bad = 0usize;
    let mut fatal_err: Option<lewton::VorbisError> = None;

    loop {
        match reader.read_dec_packet_itl() {
            Ok(Some(packet)) => {
                consecutive_bad = 0;
                if samples.len() + packet.len() > MAX_AUDIO_SAMPLES {
                    return Err(Error::new("decoded audio exceeds runtime limit"));
                }
                samples.extend_from_slice(&packet);
            }
            Ok(None) => break,
            Err(lewton::VorbisError::BadAudio(_)) => {
                bad_packets += 1;
                consecutive_bad += 1;
                if consecutive_bad >= 256 {
                    break;
                }
            }
            Err(err) => {
                fatal_err = Some(err);
                break;
            }
        }
    }

    if samples.is_empty() || bad_packets > 2 || fatal_err.is_some() {
        if let Some((sr, ch, f32s)) = decode_ogg_via_ffmpeg(bytes) {
            let pcm = f32s
                .into_iter()
                .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                .collect();
            return Ok((sr, ch, pcm));
        }
    }
    if !samples.is_empty() {
        return Ok((rate, channels, samples));
    }
    if let Some(err) = fatal_err {
        return Err(audio_error(&err));
    }
    Err(Error::new(
        "audio decoding failed: Vorbis bitstream audio decode problem",
    ))
}

fn decode(bytes: &[u8]) -> Result<Clip> {
    let audio_error =
        |message: &dyn std::fmt::Display| Error::new(format!("audio decoding failed: {message}"));
    let (rate, channels, samples) = if bytes.starts_with(b"OggS") {
        decode_ogg_vorbis(bytes, &audio_error)?
    } else if bytes.starts_with(b"RIFF") {
        let (sr, ch, f32s) = crate::nostd_codecs::decode_wav_f32(bytes)?;
        if f32s.len() > MAX_AUDIO_SAMPLES {
            return Err(Error::new("decoded audio exceeds runtime limit"));
        }
        let pcm = f32s
            .into_iter()
            .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        (sr, ch as usize, pcm)
    } else {
        return Err(Error::new(
            "unsupported sound encoding (expected WAV or Ogg Vorbis)",
        ));
    };
    if !(1..=2).contains(&channels) || rate == 0 || samples.is_empty() {
        return Err(Error::new(
            "invalid or unsupported sound channels or sample rate",
        ));
    }
    Ok(Clip {
        rate: f64::from(rate),
        channels,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
            for sample in [16_384_i16, -16_384] {
                writer.write_sample(sample).unwrap();
            }
            writer.finalize().unwrap();
        }
        bytes.into_inner()
    }

    fn archive_audio() -> Audio {
        let wave = wave();
        let mut bytes = b"FORM\0\0\0\0SOND".to_vec();
        let words = [1_u32, 24, 0, 0x65, 0, 0, 0, 0.5_f32.to_bits(), 0, 0, 0];
        bytes.extend_from_slice(&((words.len() * 4) as u32).to_le_bytes());
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(b"AUDO");
        bytes.extend_from_slice(&((12 + wave.len()) as u32).to_le_bytes());
        let blob_pointer = (bytes.len() + 8) as u32;
        for word in [1, blob_pointer, wave.len() as u32] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&wave);
        let form_len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&form_len.to_le_bytes());
        let info = crate::program::GameInfo {
            name: "".into(),
            display_name: "".into(),
            bytecode: 17,
            header_version: [2, 0, 0, 0],
            version: [2022, 8, 0, 0],
            width: 1,
            height: 1,
            last_instance: 0,
            room_order: Vec::new(),
            fps: 60.0,
            game_id: 0,
        };
        Audio::parse(&Archive::parse(&bytes).unwrap(), &info).unwrap()
    }

    #[test]
    fn embedded_click_uses_the_original_rate_when_legacy_pitch_is_zero() {
        let mut audio = archive_audio();
        let voice = audio
            .start(Path::new("."), Path::new("."), 0, PlaySound::default())
            .unwrap();
        assert!(audio.is_playing(voice));
        audio.mix_frame(60.0);
        assert_eq!(&audio.mixed()[..6], &[0.25, 0.25, -0.25, -0.25, 0.0, 0.0]);
        assert!(!audio.is_playing(voice));
    }

    #[test]
    fn playback_device_drives_audio_across_a_game_change() {
        let mut audio = archive_audio();
        let device = audio.output();
        audio.use_device_clock();
        let mut next = archive_audio();
        let voice = next
            .start(Path::new("."), Path::new("."), 0, PlaySound::default())
            .unwrap();
        audio.handoff_device(&mut next);
        next.mix_frame(60.0);
        assert!(next.mixed().is_empty());
        assert!(next.is_playing(voice));
        let mut output = [0.0; 8];
        device.render(48_000, &mut output);
        assert_eq!(&output[..2], &[0.25, 0.25]);
        assert!((-0.22..-0.20).contains(&output[2]));
        assert_eq!(output[2], output[3]);
        assert_eq!(&output[4..], &[-0.25, -0.25, 0.0, 0.0]);
        assert!(!next.is_playing(voice));
    }

    #[test]
    fn audio_group_gain_and_spatial_emitter_scale_output() {
        let mut audio = archive_audio();
        audio.set_group_gain(0, 0.5, 0.0);
        assert!((audio.group_gain(0) - 0.5).abs() < 1e-6);
        let em = audio.emitter_create();
        assert!(audio.emitter_exists(em));
        audio.emitter_gain(em, 0.5);
        audio.emitter_position(em, 100.0, 0.0, 0.0); // to the right of listener at (0,0,0)
        let _voice = audio
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    emitter: Some(em),
                    ..PlaySound::default()
                },
            )
            .unwrap();
        audio.mix_frame(60.0);
        // Right channel must be louder than left channel, and scaled by group(0.5)*emitter(0.5)
        let l = audio.mixed()[0];
        let r = audio.mixed()[1];
        assert!(r > l && r > 0.0, "expected right-panned audio, got L={l} R={r}");
        assert!((r - 0.0625).abs() < 0.01, "expected gain ~0.0625, got R={r}");
        audio.emitter_free(em);
        assert!(!audio.emitter_exists(em));
        assert!(
            !audio.is_playing(_voice),
            "audio_emitter_free must stop voices playing on that emitter"
        );
        audio.mix_frame(60.0);
        assert!(
            audio.mixed().iter().all(|&s| s == 0.0),
            "freed emitter voice must no longer output audio"
        );
    }

    #[test]
    fn emitter_free_stops_only_voices_on_that_emitter() {
        let mut audio = audio_from_wav(float_wav(1, &[0.5; 2048]));
        let em1 = audio.emitter_create();
        let em2 = audio.emitter_create();
        let v_em1 = audio
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    looping: true,
                    emitter: Some(em1),
                    ..PlaySound::default()
                },
            )
            .unwrap();
        let v_em2 = audio
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    looping: true,
                    emitter: Some(em2),
                    ..PlaySound::default()
                },
            )
            .unwrap();
        let v_plain = audio
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    looping: true,
                    ..PlaySound::default()
                },
            )
            .unwrap();
        audio.emitter_free(em1);
        assert!(!audio.emitter_exists(em1));
        assert!(!audio.is_playing(v_em1));
        assert!(audio.is_playing(v_em2));
        assert!(audio.is_playing(v_plain));
    }

    fn float_wav(channels: u16, samples: &[f32]) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        {
            let spec = hound::WavSpec {
                channels,
                sample_rate: SAMPLE_RATE,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
            for &sample in samples {
                writer.write_sample(sample).unwrap();
            }
            writer.finalize().unwrap();
        }
        bytes.into_inner()
    }

    fn audio_from_wav(wave: Vec<u8>) -> Audio {
        let mut bytes = b"FORM\0\0\0\0SOND".to_vec();
        let words = [1_u32, 24, 0, 0x65, 0, 0, 0, 1.0_f32.to_bits(), 0, 0, 0];
        bytes.extend_from_slice(&((words.len() * 4) as u32).to_le_bytes());
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(b"AUDO");
        bytes.extend_from_slice(&((12 + wave.len()) as u32).to_le_bytes());
        let blob_pointer = (bytes.len() + 8) as u32;
        for word in [1, blob_pointer, wave.len() as u32] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&wave);
        let form_len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&form_len.to_le_bytes());
        let info = crate::program::GameInfo {
            name: "".into(),
            display_name: "".into(),
            bytecode: 17,
            header_version: [2, 0, 0, 0],
            version: [2022, 8, 0, 0],
            width: 1,
            height: 1,
            last_instance: 0,
            room_order: Vec::new(),
            fps: 60.0,
            game_id: 0,
        };
        Audio::parse(&Archive::parse(&bytes).unwrap(), &info).unwrap()
    }

    #[test]
    fn audio_loop_interpolation_does_not_bleed_past_loop_end() {
        let loop_end_sec = 2.0 / f64::from(SAMPLE_RATE);

        // 1. Mono [0, 0, 1, 0], loop [0, 2), pitch 0.5 -> must stay strictly 0.0 across repeats.
        let mut mono = audio_from_wav(float_wav(1, &[0.0, 0.0, 1.0, 0.0]));
        mono.set_loop_start(0, 0.0);
        mono.set_loop_end(0, loop_end_sec);
        let voice = mono
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    looping: true,
                    pitch: Some(0.5),
                    ..PlaySound::default()
                },
            )
            .unwrap();
        let mut out = [0.0f32; 64];
        mono.output().render(SAMPLE_RATE, &mut out);
        assert!(
            out.iter().all(|&s| s.abs() < 1e-6),
            "mono loop bled past loop_end: {out:?}"
        );

        // 2. Mono with active gain ramp (voice.ramp.is_some()).
        mono.gain(voice, 0.5, 50.0);
        out.fill(0.0);
        mono.output().render(SAMPLE_RATE, &mut out);
        assert!(
            out.iter().all(|&s| s.abs() < 1e-6),
            "ramped mono loop bled past loop_end: {out:?}"
        );

        // 3. Stereo [(0,0), (0,0), (1,1), (0,0)], loop [0, 2), pitch 0.5 (non-ramped & ramped).
        let mut stereo = audio_from_wav(float_wav(2, &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0]));
        stereo.set_loop_start(0, 0.0);
        stereo.set_loop_end(0, loop_end_sec);
        let svoice = stereo
            .start(
                Path::new("."),
                Path::new("."),
                0,
                PlaySound {
                    looping: true,
                    pitch: Some(0.5),
                    ..PlaySound::default()
                },
            )
            .unwrap();
        out.fill(0.0);
        stereo.output().render(SAMPLE_RATE, &mut out);
        assert!(
            out.iter().all(|&s| s.abs() < 1e-6),
            "stereo loop bled past loop_end: {out:?}"
        );
        stereo.gain(svoice, 0.25, 50.0);
        out.fill(0.0);
        stereo.output().render(SAMPLE_RATE, &mut out);
        assert!(
            out.iter().all(|&s| s.abs() < 1e-6),
            "ramped stereo loop bled past loop_end: {out:?}"
        );

        // 4. Non-zero loop wraps interpolation from sample 1 back to sample 0 instead of sample 2.
        let mut wrap = audio_from_wav(float_wav(1, &[0.2, 0.8, -1.0, 0.0]));
        wrap.set_loop_start(0, 0.0);
        wrap.set_loop_end(0, loop_end_sec);
        wrap.start(
            Path::new("."),
            Path::new("."),
            0,
            PlaySound {
                looping: true,
                pitch: Some(0.5),
                ..PlaySound::default()
            },
        )
        .unwrap();
        let mut wout = [0.0f32; 16]; // 8 stereo output frames = 2 full loops at pitch 0.5
        wrap.output().render(SAMPLE_RATE, &mut wout);
        // Frame 3 is pos=1.5 -> midpoint between sample[1]=0.8 and sample[0]=0.2 => 0.5 (not -0.1!).
        assert!(
            (wout[6] - 0.5).abs() < 1e-5 && (wout[7] - 0.5).abs() < 1e-5,
            "expected wrapped midpoint 0.5 at pos=1.5, got ({}, {})",
            wout[6],
            wout[7]
        );
    }

    #[test]
    fn missing_external_sound_returns_minus_one_instead_of_error() {
        let mut audio = audio_from_wav(float_wav(1, &[0.0, 0.0]));
        audio.sounds.push(Some(Sound {
            name: Arc::from("snd_nonexistent_external"),
            data: None,
            path: Some(PathBuf::from("snd_nonexistent_external.ogg")),
            group: audio.builtin_group,
            index: -1,
            gain: 1.0,
            pitch: 1.0,
            offset: 0.0,
            loop_start: 0.0,
            loop_end: 0.0,
            clip: None,
        }));
        let id = (audio.sounds.len() - 1) as i32;
        assert_eq!(
            audio.start(Path::new("."), Path::new("."), id, PlaySound::default()).unwrap(),
            -1
        );
        assert_eq!(
            audio.track_length(Path::new("."), Path::new("."), id).unwrap(),
            -1.0
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_audio_stream_mixes_pauses_scales_and_clears() {
        let output = AudioOutput::default();
        output.video_reset(SAMPLE_RATE, 0.5, true);
        assert!(output.video_push_samples(&[0.4, -0.4, 0.8, -0.8, 0.2, -0.2]));

        // While paused, render outputs silence and preserves buffered samples.
        let mut buf = [0.0f32; 4];
        output.render(SAMPLE_RATE, &mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));

        // Unpause -> mixes buffered stereo frames scaled by gain (0.5).
        output.video_set_paused(false);
        output.render(SAMPLE_RATE, &mut buf);
        assert!((buf[0] - 0.2).abs() < 1e-5 && (buf[1] + 0.2).abs() < 1e-5);
        assert!((buf[2] - 0.4).abs() < 1e-5 && (buf[3] + 0.4).abs() < 1e-5);

        // Clear stops playback and outputs silence.
        output.video_clear();
        output.render(SAMPLE_RATE, &mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn audio_bus_dsp_effects_filter_delay_reverb_and_gain() {
        let mut bus = AudioBusRuntime::default();
        // Gain effect halves signal.
        bus.config.effects[0] = Some(AudioEffectParams::Gain { gain: 0.5 });
        let mut buf = [0.8f32, -0.4, 0.6, -0.2];
        bus.process(SAMPLE_RATE, &mut buf);
        assert!((buf[0] - 0.4).abs() < 1e-5 && (buf[1] + 0.2).abs() < 1e-5);

        // LPF2 at 300 Hz strongly attenuates a 10 kHz sine wave vs DC.
        let mut lpf = AudioBusRuntime::default();
        lpf.config.effects[0] = Some(AudioEffectParams::Lpf2 {
            cutoff: 300.0,
            q: 0.707,
        });
        let mut hi = vec![0.0f32; 512 * 2];
        for i in 0..512 {
            let s = (i as f32 * std::f32::consts::TAU * 10_000.0 / SAMPLE_RATE as f32).sin();
            hi[i * 2] = s;
            hi[i * 2 + 1] = s;
        }
        lpf.process(SAMPLE_RATE, &mut hi);
        let tail_peak = hi[512..]
            .iter()
            .map(|x| x.abs())
            .fold(0.0f32, f32::max);
        assert!(tail_peak < 0.05, "LPF2 should attenuate 10kHz, peak={tail_peak}");

        // HPF2 at 1000 Hz removes constant DC offset.
        let mut hpf = AudioBusRuntime::default();
        hpf.config.effects[0] = Some(AudioEffectParams::Hpf2 {
            cutoff: 1000.0,
            q: 0.707,
        });
        let mut dc = vec![1.0f32; 512 * 2];
        hpf.process(SAMPLE_RATE, &mut dc);
        assert!(dc.last().unwrap().abs() < 0.05, "HPF2 should reject DC");

        // Delay produces a delayed echo after impulse.
        let mut dly = AudioBusRuntime::default();
        dly.config.effects[0] = Some(AudioEffectParams::Delay {
            time: 0.01, // ~441 frames
            feedback: 0.5,
            mix: 0.5,
        });
        let mut imp = vec![0.0f32; 600 * 2];
        imp[0] = 1.0;
        imp[1] = 1.0;
        dly.process(SAMPLE_RATE, &mut imp);
        let echo_peak = imp[430 * 2..460 * 2]
            .iter()
            .map(|x| x.abs())
            .fold(0.0f32, f32::max);
        assert!(echo_peak > 0.4, "Delay should echo impulse, peak={echo_peak}");

        // Reverb1 produces a non-zero reverberant tail after impulse.
        let mut rev = AudioBusRuntime::default();
        rev.config.effects[0] = Some(AudioEffectParams::Reverb1 {
            size: 0.7,
            damp: 0.2,
            mix: 0.5,
        });
        let mut rimp = vec![0.0f32; 2500 * 2];
        rimp[0] = 1.0;
        rimp[1] = 1.0;
        rev.process(SAMPLE_RATE, &mut rimp);
        let rev_energy: f32 = rimp[1100 * 2..].iter().map(|x| x * x).sum();
        assert!(rev_energy > 1e-4, "Reverb1 should produce tail, energy={rev_energy}");
    }

    #[test]
    fn create_stream_returns_minus_one_on_corrupt_ogg_instead_of_crashing() {
        let mut audio = Audio::default();
        let path = std::env::temp_dir().join("gmvm_test_corrupt_vorbis.ogg");
        std::fs::write(&path, b"OggS\x00\x02not-a-valid-vorbis-stream").unwrap();
        let handle = audio.create_stream(path.clone()).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(handle, -1);
    }

    #[test]
    fn sound_gain_clamps_above_unity_to_prevent_clipping() {
        let mut audio = audio_from_wav(float_wav(1, &[0.4, 0.4, 0.4, 0.4]));
        let voice = audio
            .start(Path::new("."), Path::new("."), 0, PlaySound::default())
            .expect("start voice");
        audio.gain(voice, 100.0, 0.0);
        assert!(
            (audio.sound_gain(voice) - 1.0).abs() < 1e-6,
            "expected gain clamped to 1.0, got {}",
            audio.sound_gain(voice)
        );
        let mut out = [0.0f32; 4];
        audio.output().render(SAMPLE_RATE, &mut out);
        assert!(
            (out[0] - 0.4).abs() < 1e-4 && (out[1] - 0.4).abs() < 1e-4,
            "expected unclipped 0.4 output, got {out:?}"
        );

        audio.gain(voice, -5.0, 0.0);
        assert_eq!(audio.sound_gain(voice), 0.0);
        audio.gain(voice, f64::NAN, 0.0);
        assert_eq!(audio.sound_gain(voice), 0.0);
    }
}
