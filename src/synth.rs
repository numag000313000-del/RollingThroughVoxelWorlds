//! Real-time procedural audio shared by the game and tools/sound_lab.
//! Loops (rolling / wind / charge), one-shot SFX, a chord-pad BGM driven by
//! `chord_data::WorldBgmData`, and a master bus (ping-pong delay, Schroeder reverb,
//! DC blocker, tanh limiter). Every tunable value comes from `SoundParams`, except the
//! flight's tap and boost sounds (exp/fpv-elytra), which keep their own constants here.
//! Buffers are allocated in `new()`; `render_stereo` never allocates and never locks.

use std::f32::consts::{PI, TAU};

use crate::chord_data::{WorldBgmData, WORLD_BGM};
use crate::sound_params::{SoundParams, DEFAULT_PARAMS};

pub const SAMPLE_RATE: f32 = 48_000.0;
pub const EVENT_COUNT: usize = 8;

/// Mix-mute bits for `AudioSnapshot::mix_mute` (solo / mute in tools/sound_lab)
#[allow(dead_code)]
pub const MIX_ROLL: u32 = 1;
#[allow(dead_code)]
pub const MIX_WIND: u32 = 2;
#[allow(dead_code)]
pub const MIX_CHARGE: u32 = 4;
#[allow(dead_code)]
pub const MIX_SFX: u32 = 8;
#[allow(dead_code)]
pub const MIX_BGM: u32 = 16;

/// One-shot event kinds (index into `AudioSnapshot::events`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    Jump = 0,
    /// strength = charge ratio 0..1
    Dash = 1,
    /// strength = approach speed (m/s)
    Impact = 2,
    /// strength = shards collected so far (1..4)
    Shard = 3,
    /// strength = new world id (0..2)
    WorldSwitch = 4,
    /// Into World 1's water: strength = speed down (m/s)
    WaterEntry = 5,
    /// Out of it: strength = speed up (m/s)
    WaterExit = 6,
    /// LMB pressed in flight (first person): a light puff with a rising chime
    FlightTap = 7,
}

/// Game state as seen by the audio thread for one block.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioSnapshot {
    pub speed: f32,
    pub grounded: bool,
    /// 0..1
    pub charge: f32,
    /// 0..2
    pub world: u32,
    /// Time-of-day progress 0.0 .. 4.0 (fractional during transitions)
    pub tod: f32,
    pub muted: bool,
    pub focused: bool,
    /// Parts to silence (MIX_* bits); 0 in the game
    pub mix_mute: u32,
    /// Acoustic space around the player (acoustics.rs): 0 open sky .. 1 fully enclosed
    pub enclosure: f32,
    /// 0 tight .. 1 huge space
    pub room_size: f32,
    /// How deep the ball wades in water (src/water.rs): 0 dry .. 1 its bottom at the floor
    pub wet: f32,
    /// Per event kind: (monotonic counter, strength of the latest event)
    pub events: [(u32, f32); EVENT_COUNT],
    /// The flight's held boost is burning Energy (never with none left): its loop plays
    pub boosting: bool,
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    /// Uniform [-1, 1)
    fn white(&mut self) -> f32 {
        (self.next() >> 8) as f32 * (2.0 / 16_777_216.0) - 1.0
    }
}

/// Topology-preserving (Simper) state-variable filter.
#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

#[derive(Clone, Copy)]
struct SvfCoef {
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
}

impl SvfCoef {
    fn new(cutoff: f32, q: f32) -> Self {
        let g = (PI * cutoff.clamp(20.0, SAMPLE_RATE * 0.45) / SAMPLE_RATE).tan();
        let k = 1.0 / q.clamp(0.3, 30.0);
        let a1 = 1.0 / (1.0 + g * (g + k));
        SvfCoef { a1, a2: g * a1, a3: g * g * a1, k }
    }
}

impl Svf {
    /// Returns (low-pass, band-pass, high-pass)
    fn tick(&mut self, x: f32, c: &SvfCoef) -> (f32, f32, f32) {
        let v3 = x - self.ic2;
        let v1 = c.a1 * self.ic1 + c.a2 * v3;
        let v2 = self.ic2 + c.a2 * self.ic1 + c.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        if !self.ic1.is_finite() || !self.ic2.is_finite() {
            *self = Svf::default();
            return (0.0, 0.0, 0.0);
        }
        (v2, v1, x - c.k * v1 - v2)
    }

    /// Band-pass normalised to unity gain at the centre frequency.
    fn band(&mut self, x: f32, c: &SvfCoef) -> f32 {
        self.tick(x, c).1 * c.k
    }
}

fn midi_hz(note: f32) -> f32 {
    440.0 * 2f32.powf((note - 69.0) / 12.0)
}

fn sine(phase: f32) -> f32 {
    (TAU * phase).sin()
}

/// Triangle in [-1, 1] for phase in [0, 1)
fn tri(phase: f32) -> f32 {
    4.0 * (phase - 0.5).abs() - 1.0
}

fn wrap(phase: f32) -> f32 {
    phase - phase.floor()
}

/// PolyBLEP residual for band-limited discontinuities.
fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

/// Band-limited sawtooth in [-1, 1]
fn saw(phase: f32, inc: f32) -> f32 {
    2.0 * phase - 1.0 - poly_blep(phase, inc.clamp(1e-6, 0.5))
}

/// One-pole smoothing factor for a time constant (seconds) at a given update rate.
fn smooth_k(time_s: f32, rate: f32) -> f32 {
    1.0 - (-1.0 / (time_s.max(1e-4) * rate)).exp()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Piecewise-linear lookup over tod 0..4 (5 points).
fn tod_curve(t: f32, pts: [f32; 5]) -> f32 {
    let t = t.clamp(0.0, 4.0);
    let i = (t.floor() as usize).min(3);
    let f = t - i as f32;
    pts[i] + (pts[i + 1] - pts[i]) * f
}

fn pan_gains(pan: f32) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * 0.25 * PI;
    (a.cos(), a.sin())
}

/// Log-shaped 0..1 ramp of `speed` between `start` and `full`.
fn speed_curve(speed: f32, start: f32, full: f32) -> f32 {
    let span = (full - start).max(1.0);
    let s = (speed - start).max(0.0);
    ((1.0 + s / (span / 32.0)).ln() / 33f32.ln()).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// One-shot voices
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShotKind {
    Off,
    Jump,
    Dash,
    Impact,
    Bell,
    Chime,
    /// Into the water: the cavity's rising bloop, the splash, the spray when fast
    Splash,
    /// Out of it: a short hiss of water running off
    Liftoff,
    /// A droplet falling back (f0: its pitch)
    Drop,
    /// Flight tap: a clean puff of air, swept up
    FlightPuff,
    /// Flight tap: one note of its rising chime (f0: its pitch)
    FlightChime,
}

#[derive(Clone, Copy)]
struct OneShot {
    kind: ShotKind,
    t: f32,
    delay: f32,
    gain: f32,
    f0: f32,
    phase: f32,
    phase2: f32,
    pan: f32,
    svf: Svf,
    svf2: Svf,
}

impl OneShot {
    const OFF: OneShot = OneShot {
        kind: ShotKind::Off,
        t: 0.0,
        delay: 0.0,
        gain: 0.0,
        f0: 0.0,
        phase: 0.0,
        phase2: 0.0,
        pan: 0.0,
        svf: Svf { ic1: 0.0, ic2: 0.0 },
        svf2: Svf { ic1: 0.0, ic2: 0.0 },
    };

    fn duration(&self, p: &SoundParams) -> f32 {
        match self.kind {
            ShotKind::Off => 0.0,
            ShotKind::Jump => p.jump_time * 1.2,
            ShotKind::Dash => (p.dash_sub_decay * 6.0).max(p.dash_whoosh_time) + 0.02,
            ShotKind::Impact => p.impact_decay * 7.0 + 0.01,
            ShotKind::Bell => p.shard_decay * 5.0,
            ShotKind::Chime => p.world_decay * 5.0,
            ShotKind::Splash => p.splash_noise_time.max(p.splash_tone_time).max(0.3) + 0.01,
            ShotKind::Liftoff => p.liftoff_time + 0.01,
            ShotKind::Drop => 0.08,
            ShotKind::FlightPuff => TAP_PUFF_TIME + 0.01,
            ShotKind::FlightChime => TAP_CHIME_TIME,
        }
    }

    /// Returns (left, right, fx send)
    fn tick(&mut self, rng: &mut Rng, p: &SoundParams) -> (f32, f32, f32) {
        let dt = 1.0 / SAMPLE_RATE;
        if self.delay > 0.0 {
            self.delay -= dt;
            return (0.0, 0.0, 0.0);
        }
        let t = self.t;
        let (l, r, send) = match self.kind {
            ShotKind::Off => return (0.0, 0.0, 0.0),
            ShotKind::Jump => {
                // rising sine + a puff of air
                let dur = p.jump_time;
                let f = p.jump_f0 * (p.jump_f1 / p.jump_f0).powf((t / dur).min(1.0));
                self.phase = wrap(self.phase + f * dt);
                let env = (t / 0.005).min(1.0) * (1.0 - (t / dur).min(1.0)).powi(2);
                let air_env = (1.0 - (t / (dur * 0.7)).min(1.0)).powi(2);
                let (_, _, hp) = self.svf.tick(rng.white(), &SvfCoef::new(4000.0, 0.7));
                let s = sine(self.phase) * env * p.jump_gain + hp * air_env * p.jump_air_gain;
                (s, s, 0.1)
            }
            ShotKind::Dash => {
                // 1) sub impact: log pitch drop + soft saturation
                let f = p.dash_sub_f0 * (p.dash_sub_f1 / p.dash_sub_f0).powf((t / p.dash_sub_time).min(1.0));
                self.phase = wrap(self.phase + f * dt);
                let sub_env = (t / 0.004).min(1.0) * (-t / p.dash_sub_decay).exp();
                let drive = p.dash_sub_drive;
                let sub = (sine(self.phase) * drive).tanh() / drive.tanh() * sub_env;
                // 2) doppler whoosh: stereo high-Q band-passed noise, fast exponential sweep
                let wt = (t / p.dash_whoosh_time).min(1.0);
                let fc = p.dash_whoosh_f0 * (p.dash_whoosh_f1 / p.dash_whoosh_f0).powf(wt);
                let q = p.dash_whoosh_q;
                let wl = self.svf.band(rng.white(), &SvfCoef::new(fc * 0.94, q));
                let wr = self.svf2.band(rng.white(), &SvfCoef::new(fc * 1.06, q));
                let w_env = (t / 0.015).min(1.0) * (1.0 - wt).powf(1.5) * q.sqrt() * 0.6;
                let sub_g = 0.6 * p.dash_gain;
                let wh_g = p.dash_whoosh_gain * p.dash_gain;
                // 3) the send carries the tail into reverb / delay
                (
                    sub * sub_g + wl * w_env * wh_g,
                    sub * sub_g + wr * w_env * wh_g,
                    p.dash_send,
                )
            }
            ShotKind::Impact => {
                let f = p.impact_f0 * (p.impact_f1 / p.impact_f0).powf((t / (p.impact_decay * 2.5)).min(1.0));
                self.phase = wrap(self.phase + f * dt);
                let env = (t / 0.002).min(1.0) * (-t / p.impact_decay).exp();
                // (f0: how wet the landing was - no click of dry stone in the water)
                let click = rng.white() * (-t / 0.004).exp() * p.impact_click * (1.0 - self.f0);
                let s = (sine(self.phase) * env + click) * p.impact_gain;
                (s, s, 0.05)
            }
            ShotKind::Bell => {
                // FM bell, decaying index
                self.phase = wrap(self.phase + self.f0 * dt);
                self.phase2 = wrap(self.phase2 + self.f0 * p.shard_ratio * dt);
                let index = p.shard_index * (-t / (p.shard_decay * 0.4)).exp() + 0.15;
                let env = (t / 0.002).min(1.0) * (-t / p.shard_decay).exp();
                let s = (TAU * self.phase + index * sine(self.phase2)).sin() * env * p.shard_gain;
                (s, s, p.shard_send)
            }
            ShotKind::Chime => {
                // short low-pass swept chime: root + fifth + octave
                self.phase = wrap(self.phase + self.f0 * dt);
                self.phase2 = wrap(self.phase2 + self.f0 * 1.5 * dt);
                let x = sine(self.phase) + 0.6 * sine(self.phase2) + 0.3 * tri(wrap(self.phase * 2.0));
                let cutoff = 300.0 * 10f32.powf((t / (p.world_decay * 1.2)).min(1.0));
                let (lp, _, _) = self.svf.tick(x, &SvfCoef::new(cutoff, 0.9));
                let env = (t / 0.02).min(1.0) * (-t / p.world_decay).exp();
                let s = lp * env * p.world_gain;
                (s, s, p.world_send)
            }
            ShotKind::Splash => {
                // the cavity's bloop: a sine rising 180 -> 420 Hz over ~45 ms
                let st = p.splash_tone_time;
                let f = p.splash_f0 * (p.splash_f1 / p.splash_f0).powf((t / st).min(1.0));
                self.phase = wrap(self.phase + f * dt);
                let tone_env = (t / 0.003).min(1.0) * (1.0 - (t / st).min(1.0)).powi(2);
                // the splash: noise band-passed to ~0.8-4.5 kHz over ~0.28 s
                let nt = p.splash_noise_time;
                let noise_env = (t / 0.004).min(1.0) * (1.0 - (t / nt).min(1.0)).powi(3);
                let n = self.svf.band(rng.white(), &SvfCoef::new(p.splash_noise_hz, p.splash_noise_q));
                // fine spray (f0: the share of a fast entry)
                let (_, _, hp) = self.svf2.tick(rng.white(), &SvfCoef::new(6500.0, 0.7));
                let spray_env = self.f0 * (t / 0.002).min(1.0) * (-t / 0.06).exp();
                let s = (sine(self.phase) * tone_env * p.splash_tone_gain
                    + n * noise_env * p.splash_noise_gain
                    + hp * spray_env * p.splash_spray_gain)
                    * p.splash_gain;
                (s, s, p.water_send)
            }
            ShotKind::Liftoff => {
                // water running off: noise band-passed to ~1.2-5 kHz over ~0.13 s
                let lt = p.liftoff_time;
                let env = (t / 0.01).min(1.0) * (1.0 - (t / lt).min(1.0)).powi(2);
                let s = self.svf.band(rng.white(), &SvfCoef::new(p.liftoff_hz, p.liftoff_q)) * env * p.liftoff_gain;
                (s, s, p.water_send)
            }
            ShotKind::Drop => {
                // a short sine chirping up
                let f = self.f0 * (1.0 + 0.8 * (t / 0.015).min(1.0));
                self.phase = wrap(self.phase + f * dt);
                let env = (t / 0.001).min(1.0) * (-t / 0.012).exp();
                let s = sine(self.phase) * env * p.drop_gain;
                (s, s, p.water_send)
            }
            ShotKind::FlightPuff => {
                // noise band-passed, its centre swept up TAP_PUFF_HZ, gone in TAP_PUFF_TIME
                let u = (t / TAP_PUFF_TIME).min(1.0);
                let fc = TAP_PUFF_HZ[0] * (TAP_PUFF_HZ[1] / TAP_PUFF_HZ[0]).powf(u);
                let n = self.svf.band(rng.white(), &SvfCoef::new(fc, TAP_PUFF_Q));
                let env = (t / 0.004).min(1.0) * (1.0 - u).powi(2);
                let s = n * env * TAP_PUFF_GAIN;
                (s, s, TAP_SEND)
            }
            ShotKind::FlightChime => {
                // a clear sine with a touch of its octave: quick attack, a short ring, faded
                // right out by the end (no cut)
                self.phase = wrap(self.phase + self.f0 * dt);
                let env = (t / 0.003).min(1.0) * (-t / TAP_CHIME_DECAY).exp() * (1.0 - t / TAP_CHIME_TIME).max(0.0);
                let s = (sine(self.phase) + 0.12 * sine(wrap(self.phase * 2.0))) * env * TAP_CHIME_GAIN;
                (s, s, TAP_SEND)
            }
        };
        self.t += dt;
        if self.t >= self.duration(p) {
            self.kind = ShotKind::Off;
        }
        let (gl, gr) = pan_gains(self.pan);
        let g = self.gain;
        (l * g * gl * std::f32::consts::SQRT_2, r * g * gr * std::f32::consts::SQRT_2, (l + r) * 0.5 * g * send)
    }
}

// ---------------------------------------------------------------------------
// Master-bus effects
// ---------------------------------------------------------------------------

struct Comb {
    buf: Box<[f32]>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Comb { buf: vec![0.0; len].into_boxed_slice(), idx: 0, store: 0.0 }
    }
    fn tick(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let y = self.buf[self.idx];
        self.store = y * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = x + self.store * feedback;
        self.idx = (self.idx + 1) % self.buf.len();
        y
    }
}

struct Allpass {
    buf: Box<[f32]>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Allpass { buf: vec![0.0; len].into_boxed_slice(), idx: 0 }
    }
    fn tick(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        let y = b - x;
        self.buf[self.idx] = x + b * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        y
    }
}

/// Schroeder reverb: 4 parallel damped combs + 2 series allpasses per channel
/// (right channel uses slightly longer delays for stereo width).
struct Reverb {
    combs: [[Comb; 4]; 2],
    allpasses: [[Allpass; 2]; 2],
}

impl Reverb {
    fn new() -> Self {
        // Freeverb tunings (44.1 kHz) scaled to 48 kHz; right = left + 25 samples
        const COMB: [usize; 4] = [1214, 1293, 1390, 1476];
        const AP: [usize; 2] = [605, 480];
        let ch = |spread: usize| (COMB.map(|l| Comb::new(l + spread)), AP.map(|l| Allpass::new(l + spread)));
        let (cl, al) = ch(0);
        let (cr, ar) = ch(25);
        Reverb { combs: [cl, cr], allpasses: [al, ar] }
    }
    fn tick(&mut self, x: f32, room: f32, damp: f32) -> (f32, f32) {
        let mut out = [0.0f32; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            let mut s = 0.0;
            for c in self.combs[ch].iter_mut() {
                s += c.tick(x, room, damp);
            }
            for a in self.allpasses[ch].iter_mut() {
                s = a.tick(s);
            }
            *o = s;
        }
        (out[0], out[1])
    }
}

/// Ping-pong delay (times from SoundParams, up to 1 s) with damped feedback.
struct PingPong {
    l: Box<[f32]>,
    r: Box<[f32]>,
    w: usize,
    damp_l: f32,
    damp_r: f32,
}

impl PingPong {
    const LEN: usize = SAMPLE_RATE as usize + 1;
    fn new() -> Self {
        PingPong {
            l: vec![0.0; Self::LEN].into_boxed_slice(),
            r: vec![0.0; Self::LEN].into_boxed_slice(),
            w: 0,
            damp_l: 0.0,
            damp_r: 0.0,
        }
    }
    fn tick(&mut self, x: f32, p: &SoundParams) -> (f32, f32) {
        let read = |buf: &[f32], time: f32, w: usize| {
            let d = ((time.clamp(0.01, 1.0) * SAMPLE_RATE) as usize).clamp(1, Self::LEN - 1);
            buf[(w + Self::LEN - d) % Self::LEN]
        };
        let dl = read(&self.l, p.delay_time_l, self.w);
        let dr = read(&self.r, p.delay_time_r, self.w);
        self.damp_l += (dr - self.damp_l) * 0.35;
        self.damp_r += (dl - self.damp_r) * 0.35;
        let fb = p.delay_feedback.clamp(0.0, 0.95);
        self.l[self.w] = x + self.damp_l * fb;
        self.r[self.w] = self.damp_r * fb;
        self.w = (self.w + 1) % Self::LEN;
        (dl, dr)
    }
}

// ---------------------------------------------------------------------------
// Synth
// ---------------------------------------------------------------------------

const MAX_SHOTS: usize = 16;
const PAD_VOICES: usize = 6;
/// Parameter / filter-coefficient update interval (samples)
const CONTROL_BLOCK: usize = 32;
/// The enclosure never pushes the reverb comb feedback above this (a higher
/// `reverb_room` set by hand is kept as is)
const REVERB_FEEDBACK_CAP: f32 = 0.94;
/// BGM low-pass cutoff in the open (effectively bypassed)
const CAVE_LPF_OPEN_HZ: f32 = 18_000.0;

// Flight sounds (exp/fpv-elytra). Their own constants, outside SoundParams (the sound_lab
// presets are untouched); in the SFX group (mix / mute / focus as every one-shot). Pitches sit
// on the world's chord key, moved into the octave from C5 (FLIGHT_ROOT_LO).
const FLIGHT_ROOT_LO: f32 = 72.0;
/// Tap: a clean air puff (band-passed noise swept up, ~0.16 s) under a quick rising chime
/// (root, fifth, octave, TAP_ARP_S apart, ringing ~0.3 s)
const TAP_PUFF_TIME: f32 = 0.16;
const TAP_PUFF_HZ: [f32; 2] = [1600.0, 4200.0];
const TAP_PUFF_Q: f32 = 1.4;
const TAP_PUFF_GAIN: f32 = 0.16;
const TAP_ARP: [f32; 3] = [0.0, 7.0, 12.0];
const TAP_ARP_S: f32 = 0.035;
const TAP_CHIME_TIME: f32 = 0.38;
const TAP_CHIME_DECAY: f32 = 0.1;
const TAP_CHIME_GAIN: f32 = 0.045;
const TAP_SEND: f32 = 0.25;
/// A press this soon after the last makes no sound; the chime waits TAP_CHIME_GAP_S
const TAP_COOLDOWN_S: f32 = 0.06;
const TAP_CHIME_GAP_S: f32 = 0.14;
/// Boost (only while Energy burns): a bright air stream (band-passed noise whose centre
/// rises 1.8 -> 4.2 kHz from 60 to 220 m/s, breathing slowly) and a soft shimmer of root,
/// fifth, ninth and octave (sine + a little triangle, each with its own slow tremolo; the
/// ninth and octave open up with the speed). Eased in over BOOST_ATTACK_S, out over
/// BOOST_RELEASE_S (-35 dB in 0.1 s: no click when the Energy runs out or LMB is let go)
const BOOST_ATTACK_S: f32 = 0.06;
const BOOST_RELEASE_S: f32 = 0.025;
const BOOST_AIR_HZ: [f32; 2] = [1800.0, 4200.0];
const BOOST_AIR_Q: f32 = 1.6;
const BOOST_AIR_GAIN: f32 = 0.08;
const BOOST_CHORD: [f32; 4] = [0.0, 7.0, 14.0, 12.0];
const BOOST_CHORD_GAIN: [f32; 4] = [0.03, 0.024, 0.015, 0.018];
const BOOST_CHORD_PAN: [f32; 4] = [0.0, -0.35, 0.35, 0.0];
/// Tremolo rates of the four notes and the air's sweep (Hz)
const BOOST_LFO_HZ: [f32; 5] = [3.1, 4.3, 5.3, 3.7, 0.7];
const BOOST_SEND: f32 = 0.15;

#[derive(Clone, Copy, Default)]
struct PadVoice {
    freq: f32,
    pa: f32,
    pb: f32,
}

/// Slow, non-periodic wobble: two incommensurate LFOs plus low-passed noise.
#[derive(Clone, Copy, Default)]
struct Wobble {
    a: f32,
    b: f32,
    n: f32,
}

impl Wobble {
    fn tick(&mut self, rate: f32, block_dt: f32, rng: &mut Rng) -> f32 {
        self.a = wrap(self.a + rate * block_dt);
        self.b = wrap(self.b + rate * 1.618 * block_dt);
        self.n += (rng.white() - self.n) * (rate * block_dt * 4.0).min(1.0);
        (0.45 * sine(self.a) + 0.35 * sine(self.b) + 0.6 * self.n).clamp(-1.0, 1.0)
    }
}

pub struct AudioSynth {
    params: SoundParams,
    worlds: [WorldBgmData; 3],
    rng: Rng,
    last_events: [u32; EVENT_COUNT],
    events_primed: bool,

    // smoothed controls (updated per control block)
    speed_s: f32,
    grounded_s: f32,
    charge_s: f32,
    charge_gate_s: f32,
    tod_s: f32,
    enclosure_s: f32,
    room_s: f32,
    /// How deep the ball wades: this block's (the landing thud's cut) and smoothed
    wet_now: f32,
    wet_s: f32,
    master_vol: f32,
    part_gain: [f32; 5],

    // rolling
    brown: f32,
    roll_svf: Svf,
    roll_am: f32,
    roll_c: SvfCoef,
    // wading (replaces the dry roll in the water): low band of noise, slowly swelling, and spray
    wade_svf: [Svf; 2],
    wade_c: SvfCoef,
    wade_wobble: Wobble,
    wade_mod: f32,
    spray_svf: [Svf; 2],
    spray_c: SvfCoef,
    // wind: low air + 2 resonant whistles x 2 channels
    air_svf: Svf,
    air_c: SvfCoef,
    whistle_svf: [[Svf; 2]; 2],
    whistle_c: [[SvfCoef; 2]; 2],
    wobble: [Wobble; 2],
    // charge
    charge_ph: [f32; 4],
    charge_svf: Svf,
    charge_c: SvfCoef,
    charge_pulse: f32,
    shimmer_svf: Svf,

    shots: [OneShot; MAX_SHOTS],

    // flight: the tap's cooldown clocks, the boost loop
    tap_age: f32,
    chime_age: f32,
    boost_s: f32,
    boost_air_svf: [Svf; 2],
    boost_air_c: [SvfCoef; 2],
    boost_air_gain: f32,
    boost_ph: [f32; 4],
    boost_freq: [f32; 4],
    boost_amp: [f32; 4],
    boost_lfo: [f32; 5],

    // BGM
    music_world: usize,
    bgm_gain: f32,
    step: usize,
    beat_pos: f32,
    pad: [[PadVoice; PAD_VOICES]; 2],
    pad_count: [usize; 2],
    pad_layer: usize,
    pad_mix: f32,
    pad_svf: [Svf; 2],
    pad_c: SvfCoef,
    /// BGM low-pass that closes with the enclosure
    cave_svf: [Svf; 2],
    cave_c: SvfCoef,
    lfo: f32,
    bass_freq: f32,
    bass_target: f32,
    bass_phase: f32,

    // master bus
    delay: PingPong,
    reverb: Reverb,
    dc_x: [f32; 2],
    dc_y: [f32; 2],
    /// Peak |sample| before the limiter during the last render (meters / clip warning)
    pub peak_pre: [f32; 2],
}

impl Default for AudioSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSynth {
    pub fn new() -> Self {
        let mut s = AudioSynth {
            params: DEFAULT_PARAMS,
            worlds: WORLD_BGM,
            rng: Rng(0x9E37_79B9),
            last_events: [0; EVENT_COUNT],
            events_primed: false,
            speed_s: 0.0,
            grounded_s: 0.0,
            charge_s: 0.0,
            charge_gate_s: 0.0,
            tod_s: 0.0,
            enclosure_s: 0.0,
            room_s: 0.5,
            wet_now: 0.0,
            wet_s: 0.0,
            master_vol: 0.0,
            part_gain: [1.0; 5],
            brown: 0.0,
            roll_svf: Svf::default(),
            roll_am: 0.0,
            roll_c: SvfCoef::new(200.0, 1.0),
            wade_svf: [Svf::default(); 2],
            wade_c: SvfCoef::new(420.0, 0.9),
            wade_wobble: Wobble { a: 0.21, b: 0.55, n: 0.0 },
            wade_mod: 1.0,
            spray_svf: [Svf::default(); 2],
            spray_c: SvfCoef::new(2600.0, 0.87),
            air_svf: Svf::default(),
            air_c: SvfCoef::new(100.0, 0.7),
            whistle_svf: [[Svf::default(); 2]; 2],
            whistle_c: [[SvfCoef::new(500.0, 8.0); 2]; 2],
            wobble: [Wobble::default(), Wobble { a: 0.37, b: 0.71, n: 0.0 }],
            charge_ph: [0.0; 4],
            charge_svf: Svf::default(),
            charge_c: SvfCoef::new(500.0, 0.7),
            charge_pulse: 0.0,
            shimmer_svf: Svf::default(),
            shots: [OneShot::OFF; MAX_SHOTS],
            tap_age: 10.0,
            chime_age: 10.0,
            boost_s: 0.0,
            boost_air_svf: [Svf::default(); 2],
            boost_air_c: [SvfCoef::new(BOOST_AIR_HZ[0], BOOST_AIR_Q); 2],
            boost_air_gain: 0.0,
            boost_ph: [0.0; 4],
            boost_freq: [0.0; 4],
            boost_amp: [0.0; 4],
            boost_lfo: [0.0, 0.25, 0.5, 0.75, 0.0],
            music_world: 0,
            bgm_gain: 0.0,
            step: 0,
            beat_pos: 0.0,
            pad: [[PadVoice::default(); PAD_VOICES]; 2],
            pad_count: [0; 2],
            pad_layer: 0,
            pad_mix: 1.0,
            pad_svf: [Svf::default(); 2],
            pad_c: SvfCoef::new(800.0, 0.7),
            cave_svf: [Svf::default(); 2],
            cave_c: SvfCoef::new(CAVE_LPF_OPEN_HZ, 0.6),
            lfo: 0.0,
            bass_freq: 0.0,
            bass_target: 0.0,
            bass_phase: 0.0,
            delay: PingPong::new(),
            reverb: Reverb::new(),
            dc_x: [0.0; 2],
            dc_y: [0.0; 2],
            peak_pre: [0.0; 2],
        };
        s.load_step(0, true);
        s
    }

    /// Replace the sound parameters (tools/sound_lab live tuning).
    pub fn set_params(&mut self, p: &SoundParams) {
        self.params = *p;
    }

    /// Replace the chord progressions; restarts the current world's progression.
    pub fn set_bgm(&mut self, worlds: &[WorldBgmData; 3]) {
        self.worlds = *worlds;
        self.step = 0;
        self.beat_pos = 0.0;
        self.load_step(0, false);
    }

    /// Load chord step `index` of the current world into the inactive pad layer
    /// (crossfade), or directly into the active one.
    fn load_step(&mut self, index: usize, immediate: bool) {
        let w = self.worlds[self.music_world];
        let target = if immediate { self.pad_layer } else { 1 - self.pad_layer };
        // an empty progression crossfades to silence (pad and bass) like any other step
        let (notes, count) = match w.steps.get(index % w.steps.len().max(1)) {
            Some(step) => (step.notes, (step.count as usize).min(PAD_VOICES)),
            None => ([0; 6], 0),
        };
        let tr = w.transpose as f32;
        for (i, v) in self.pad[target].iter_mut().enumerate().take(count) {
            v.freq = midi_hz(notes[i] as f32 + tr);
        }
        self.pad_count[target] = count;
        // sub bass: lowest chord note one octave down
        if let Some(low) = notes[..count].iter().min() {
            self.bass_target = midi_hz(*low as f32 + tr - 12.0);
            if self.bass_freq <= 0.0 {
                self.bass_freq = self.bass_target;
            }
        }
        if immediate {
            self.pad_mix = 1.0;
            self.bass_freq = self.bass_target;
        } else {
            self.pad_layer = target;
            self.pad_mix = 0.0;
        }
    }

    fn spawn(&mut self, shot: OneShot) {
        let slot = self.shots.iter().position(|s| s.kind == ShotKind::Off).unwrap_or_else(|| {
            // steal the oldest
            let mut best = 0;
            for (i, s) in self.shots.iter().enumerate() {
                if s.t > self.shots[best].t {
                    best = i;
                }
            }
            best
        });
        self.shots[slot] = shot;
    }

    fn trigger(&mut self, kind: AudioEvent, strength: f32) {
        let base = OneShot { gain: 1.0, ..OneShot::OFF };
        match kind {
            AudioEvent::Jump => self.spawn(OneShot { kind: ShotKind::Jump, ..base }),
            AudioEvent::Dash => {
                let g = 0.4 + 0.6 * strength.clamp(0.0, 1.0);
                self.spawn(OneShot { kind: ShotKind::Dash, gain: g, ..base });
            }
            AudioEvent::Impact => {
                let g = ((strength - 3.5) / 15.0).clamp(0.08, 1.0);
                // in the water no dry stone thud (the splash plays): cut down, without its click
                let wet = self.wet_now.max(self.wet_s).clamp(0.0, 1.0);
                let g = g * (1.0 - self.params.water_impact_duck.clamp(0.0, 1.0) * wet);
                self.spawn(OneShot { kind: ShotKind::Impact, gain: g, f0: wet, ..base });
            }
            AudioEvent::WaterEntry => {
                let v = if strength.is_finite() { strength.max(0.0) } else { 0.0 };
                let g = (0.4 + v / 15.0).min(1.0);
                let fast = smoothstep(4.0, 15.0, v);
                self.spawn(OneShot { kind: ShotKind::Splash, gain: g, f0: fast, ..base });
                // droplets falling back, more after a fast entry
                for _ in 0..2 + (fast * 3.0) as usize {
                    self.spawn_drop(0.08, 0.4, g);
                }
            }
            AudioEvent::WaterExit => {
                let v = if strength.is_finite() { strength.max(0.0) } else { 0.0 };
                let g = ((v + 1.0) / 6.0).clamp(0.3, 1.0);
                self.spawn(OneShot { kind: ShotKind::Liftoff, gain: g, ..base });
                for _ in 0..3 {
                    self.spawn_drop(0.05, 0.4, g);
                }
            }
            AudioEvent::FlightTap => {
                // hammered presses: none closer than TAP_COOLDOWN_S, the chime at most every
                // TAP_CHIME_GAP_S (the puff alone between) - no pile-up
                if self.tap_age < TAP_COOLDOWN_S {
                    return;
                }
                self.tap_age = 0.0;
                self.spawn(OneShot { kind: ShotKind::FlightPuff, ..base });
                if self.chime_age >= TAP_CHIME_GAP_S {
                    self.chime_age = 0.0;
                    let root = self.flight_root();
                    for (i, off) in TAP_ARP.iter().enumerate() {
                        self.spawn(OneShot {
                            kind: ShotKind::FlightChime,
                            delay: i as f32 * TAP_ARP_S,
                            f0: midi_hz(root + off),
                            pan: (i as f32 - 1.0) * 0.3,
                            ..base
                        });
                    }
                }
            }
            AudioEvent::Shard => {
                // rising arpeggio over the current chord root; the 4th resolves to a maj9 chord
                let count = strength.round().clamp(1.0, 4.0) as usize;
                let w = self.worlds[self.music_world];
                let key = w
                    .steps
                    .first()
                    .map(|s| s.notes[..(s.count as usize).clamp(1, 6)].iter().copied().min().unwrap_or(62))
                    .unwrap_or(62) as f32
                    + w.transpose as f32
                    + 24.0;
                let (notes, n): ([f32; 5], usize) = match count {
                    1 => ([0.0, 7.0, 12.0, 0.0, 0.0], 3),
                    2 => ([2.0, 9.0, 14.0, 0.0, 0.0], 3),
                    3 => ([4.0, 11.0, 16.0, 19.0, 0.0], 4),
                    _ => ([0.0, 4.0, 7.0, 11.0, 14.0], 5),
                };
                let lift = if count >= 4 { 12.0 } else { 0.0 };
                let spacing = self.params.shard_spacing;
                for (i, off) in notes.iter().take(n).enumerate() {
                    self.spawn(OneShot {
                        kind: ShotKind::Bell,
                        delay: i as f32 * spacing,
                        gain: if count >= 4 { 0.8 } else { 1.0 },
                        f0: midi_hz(key + off + lift - 12.0),
                        pan: (i as f32 / (n.max(2) - 1) as f32) * 1.2 - 0.6,
                        ..base
                    });
                }
            }
            AudioEvent::WorldSwitch => {
                let w = (strength.round() as usize).min(2);
                let root = WORLD_BGM[w]
                    .steps
                    .first()
                    .map(|s| s.notes[..(s.count as usize).clamp(1, 6)].iter().copied().min().unwrap_or(50))
                    .unwrap_or(50) as f32;
                self.spawn(OneShot { kind: ShotKind::Chime, f0: midi_hz(root - 12.0), ..base });
            }
        }
    }

    /// The flight sounds' root (MIDI): the current world's chord key (its first chord's lowest
    /// note, transposed) moved into the octave from FLIGHT_ROOT_LO
    fn flight_root(&self) -> f32 {
        let w = self.worlds[self.music_world];
        let low = w
            .steps
            .first()
            .map(|s| s.notes[..(s.count as usize).clamp(1, 6)].iter().copied().min().unwrap_or(62))
            .unwrap_or(62) as f32
            + w.transpose as f32;
        FLIGHT_ROOT_LO + (low - FLIGHT_ROOT_LO).rem_euclid(12.0)
    }

    /// A droplet after `from` .. `from + span` s, at a random pitch and place
    fn spawn_drop(&mut self, from: f32, span: f32, gain: f32) {
        let u = 0.5 + 0.5 * self.rng.white();
        let pitch = 0.5 + 0.5 * self.rng.white();
        let pan = self.rng.white() * 0.6;
        self.spawn(OneShot { kind: ShotKind::Drop, delay: from + span * u, gain, f0: 1400.0 + 1800.0 * pitch, pan, ..OneShot::OFF });
    }

    fn handle_events(&mut self, snap: &AudioSnapshot) {
        const KINDS: [AudioEvent; EVENT_COUNT] = [
            AudioEvent::Jump,
            AudioEvent::Dash,
            AudioEvent::Impact,
            AudioEvent::Shard,
            AudioEvent::WorldSwitch,
            AudioEvent::WaterEntry,
            AudioEvent::WaterExit,
            AudioEvent::FlightTap,
        ];
        for (i, kind) in KINDS.iter().enumerate() {
            let (count, strength) = snap.events[i];
            if self.events_primed && count != self.last_events[i] {
                self.trigger(*kind, strength);
            }
            self.last_events[i] = count;
        }
        self.events_primed = true;
    }

    /// Per control block: smooth the controls, update filter coefficients, run the BGM clock.
    fn control(&mut self, snap: &AudioSnapshot, block: usize) {
        let p = self.params;
        let rate = SAMPLE_RATE / block as f32;
        let block_dt = block as f32 / SAMPLE_RATE;
        // (NaN -> 0; capped at the stress tests' 1000 m/s, far above the 220 m/s flight)
        let speed = if snap.speed.is_nan() { 0.0 } else { snap.speed.clamp(0.0, 1000.0) };
        self.speed_s += (speed - self.speed_s) * smooth_k(0.08, rate);
        let grounded = if snap.grounded { 1.0 } else { 0.0 };
        self.grounded_s += (grounded - self.grounded_s) * smooth_k(0.06, rate);
        self.charge_s += (snap.charge.clamp(0.0, 1.0) - self.charge_s) * smooth_k(0.05, rate);
        let gate = if snap.charge > 0.01 { 1.0 } else { 0.0 };
        self.charge_gate_s += (gate - self.charge_gate_s) * smooth_k(0.03, rate);
        self.tod_s += (snap.tod.clamp(0.0, 4.0) - self.tod_s) * smooth_k(0.5, rate);
        // the game already smooths the probe (0.45 s); this only removes zipper steps
        let enclosure = if snap.enclosure.is_finite() { snap.enclosure.clamp(0.0, 1.0) } else { 0.0 };
        let room = if snap.room_size.is_finite() { snap.room_size.clamp(0.0, 1.0) } else { 0.5 };
        self.enclosure_s += (enclosure - self.enclosure_s) * smooth_k(0.15, rate);
        self.room_s += (room - self.room_s) * smooth_k(0.15, rate);
        self.wet_s += (self.wet_now - self.wet_s) * smooth_k(0.05, rate);
        // BGM low-pass: log-interpolated from fully open toward cave_bgm_lpf_hz
        let lp_open = CAVE_LPF_OPEN_HZ.ln();
        let lp_cave = p.cave_bgm_lpf_hz.clamp(20.0, CAVE_LPF_OPEN_HZ).ln();
        self.cave_c = SvfCoef::new((lp_open + (lp_cave - lp_open) * self.enclosure_s).exp(), 0.6);
        let (vol_target, vol_time) = if snap.muted {
            (0.0, 0.05)
        } else if !snap.focused {
            (0.0, 0.3)
        } else {
            (1.0, 0.3)
        };
        self.master_vol += (vol_target - self.master_vol) * smooth_k(vol_time, rate);
        for (i, g) in self.part_gain.iter_mut().enumerate() {
            let target = if snap.mix_mute & (1 << i) != 0 { 0.0 } else { 1.0 };
            *g += (target - *g) * smooth_k(0.03, rate);
        }

        // Flight: the tap's clocks; the boost's gate eases in / out, its air band and upper
        // notes open with the speed
        self.tap_age = (self.tap_age + block_dt).min(10.0);
        self.chime_age = (self.chime_age + block_dt).min(10.0);
        let (target, time) = if snap.boosting { (1.0, BOOST_ATTACK_S) } else { (0.0, BOOST_RELEASE_S) };
        self.boost_s += (target - self.boost_s) * smooth_k(time, rate);
        if self.boost_s > 1e-5 {
            let lift = smoothstep(60.0, 220.0, self.speed_s);
            for (ph, hz) in self.boost_lfo.iter_mut().zip(BOOST_LFO_HZ) {
                *ph = wrap(*ph + hz * block_dt);
            }
            let sweep = 1.0 + 0.08 * sine(self.boost_lfo[4]);
            let fc = BOOST_AIR_HZ[0] * (BOOST_AIR_HZ[1] / BOOST_AIR_HZ[0]).powf(lift) * sweep;
            self.boost_air_c = [SvfCoef::new(fc * 0.96, BOOST_AIR_Q), SvfCoef::new(fc * 1.04, BOOST_AIR_Q)];
            self.boost_air_gain = BOOST_AIR_GAIN * (0.7 + 0.3 * lift);
            let root = self.flight_root();
            for k in 0..4 {
                self.boost_freq[k] = midi_hz(root + BOOST_CHORD[k]);
                let open = if k >= 2 { 0.4 + 0.6 * lift } else { 1.0 };
                self.boost_amp[k] = BOOST_CHORD_GAIN[k] * open * (0.8 + 0.2 * sine(self.boost_lfo[k]));
            }
        }

        // Rolling: band-pass follows the speed (log)
        let sp = self.speed_s;
        let roll_t = ((1.0 + sp / 5.0).ln() / 9f32.ln()).min(1.0);
        self.roll_c = SvfCoef::new(p.roll_freq_lo + (p.roll_freq_hi - p.roll_freq_lo) * roll_t, p.roll_q);
        // Wading: the low band swells slowly (faster as the ball goes faster), the spray band
        let wade_t = (sp / p.wade_full_speed.max(1.0)).min(1.0);
        let wob = self.wade_wobble.tick(p.wade_mod_rate * (0.6 + 0.8 * wade_t), block_dt, &mut self.rng);
        self.wade_mod = 1.0 - p.wade_mod_depth.clamp(0.0, 1.0) * (0.5 + 0.5 * wob);
        self.wade_c = SvfCoef::new(p.wade_hz, p.wade_q);
        self.spray_c = SvfCoef::new(p.wade_spray_hz, 0.87);

        // Wind: low air + two resonant whistles whose centres wobble slowly and rise with speed
        let w = self.wind_amount();
        self.air_c = SvfCoef::new(p.wind_air_lo + (p.wind_air_hi - p.wind_air_lo) * w, 0.7);
        let pitch = 1.0 + (p.wind_speed_pitch - 1.0) * w;
        let bases = [(p.wind_w1_freq, p.wind_w1_q), (p.wind_w2_freq, p.wind_w2_q)];
        for (k, (base, q)) in bases.iter().enumerate() {
            let wob = self.wobble[k].tick(p.wind_wobble_rate * (1.0 + k as f32 * 0.37), block_dt, &mut self.rng);
            let f = base * pitch * (1.0 + p.wind_wobble_depth * wob).max(0.2);
            let off = p.wind_stereo_offset * 0.5;
            self.whistle_c[k] = [SvfCoef::new(f * (1.0 - off), *q), SvfCoef::new(f * (1.0 + off), *q)];
        }

        // Charge: resonant LP opens (and resonates) with the charge, pulse accelerates
        let c = self.charge_s;
        self.charge_c = SvfCoef::new(
            p.charge_cutoff_lo + (p.charge_cutoff_hi - p.charge_cutoff_lo) * c.powf(1.5),
            p.charge_res_lo + (p.charge_res_hi - p.charge_res_lo) * c,
        );

        // BGM: world switch fades out, swaps the progression, fades back in
        let switching = snap.world as usize != self.music_world;
        let target = if switching { 0.0 } else { 1.0 };
        let t = if switching { 0.25 } else { 1.2 };
        self.bgm_gain += (target - self.bgm_gain) * smooth_k(t, rate);
        if switching && self.bgm_gain < 0.01 {
            self.music_world = (snap.world as usize).min(2);
            self.step = 0;
            self.beat_pos = 0.0;
            self.load_step(0, true);
        }
        self.pad_mix = (self.pad_mix + block_dt / p.pad_xfade.max(0.01)).min(1.0);
        self.lfo = wrap(self.lfo + p.pad_lfo_rate * block_dt);
        let cut_pts = [p.pad_cut_tod0, p.pad_cut_tod1, p.pad_cut_tod2, p.pad_cut_tod3, p.pad_cut_tod4];
        let cutoff = tod_curve(self.tod_s, cut_pts) * (1.0 + p.pad_lfo_depth * sine(self.lfo));
        self.pad_c = SvfCoef::new(cutoff, p.pad_res);
        self.bass_freq += (self.bass_target - self.bass_freq) * smooth_k(p.bass_glide, rate);

        // Chord clock (beats)
        let wd = self.worlds[self.music_world];
        if !wd.steps.is_empty() {
            self.beat_pos += block_dt * wd.bpm.max(1.0) / 60.0;
            let beats = wd.steps[self.step % wd.steps.len()].beats.max(0.25);
            if self.beat_pos >= beats {
                self.beat_pos -= beats;
                self.step = (self.step + 1) % wd.steps.len();
                self.load_step(self.step, false);
            }
        }
    }

    fn wind_amount(&self) -> f32 {
        let p = &self.params;
        speed_curve(self.speed_s, p.wind_start_speed, p.wind_full_speed.max(p.wind_start_speed + 1.0))
    }

    /// Render one block of stereo samples in [-1, 1].
    pub fn render_stereo(&mut self, snap: &AudioSnapshot, out: &mut [[f32; 2]]) {
        self.wet_now = if snap.wet.is_finite() { snap.wet.clamp(0.0, 1.0) } else { 0.0 };
        self.handle_events(snap);
        let dt = 1.0 / SAMPLE_RATE;
        self.peak_pre = [0.0; 2];
        let mut i = 0;
        while i < out.len() {
            let n = CONTROL_BLOCK.min(out.len() - i);
            self.control(snap, n);
            let p = self.params;
            let [g_roll, g_wind, g_charge, g_sfx, g_bgm] = self.part_gain;

            // per-block gains
            let sp = self.speed_s;
            // (in the water the dry roll gives way to the wading)
            let wet = self.wet_s;
            let roll_gain = self.grounded_s * (sp / 8.0).min(1.0) * p.roll_gain * g_roll * (1.0 - wet);
            let wade_t = (sp / p.wade_full_speed.max(1.0)).min(1.0);
            let wade_gain = wet * wade_t * p.wade_gain * self.wade_mod * g_roll;
            let spray_gain = wet * smoothstep(0.3, 1.0, wade_t) * p.wade_spray_gain * g_roll;
            let roll_am_rate = (sp / PI).min(40.0); // ball revolutions per second
            let w = self.wind_amount();
            let cave = self.enclosure_s;
            let wind_gain = p.wind_gain * w.powf(0.7) * g_wind * (1.0 - cave * p.cave_wind_atten).max(0.0);
            let air_gain = p.wind_air_gain * wind_gain * 2.5;
            let w_gain = [p.wind_w1_gain * p.wind_w1_q.sqrt(), p.wind_w2_gain * p.wind_w2_q.sqrt()];
            let c = self.charge_s;
            let charge_gain = self.charge_gate_s * p.charge_gain * g_charge;
            let charge_f = p.charge_base_hz * 2f32.powf(p.charge_pitch_rise * c / 12.0);
            let detune = 2f32.powf(p.charge_detune / 1200.0);
            let pulse_rate = p.charge_pulse_lo + (p.charge_pulse_hi - p.charge_pulse_lo) * c;
            let shimmer = smoothstep(0.75, 1.0, c) * p.charge_shimmer_gain;
            let rev_pts = [p.rev_tod0, p.rev_tod1, p.rev_tod2, p.rev_tod3, p.rev_tod4];
            let reverb_send = tod_curve(self.tod_s, rev_pts);
            let bgm = self.bgm_gain * p.bgm_gain * g_bgm;
            let pad_detune = 2f32.powf(p.pad_detune / 1200.0);
            let wave_norm = 1.0 / (p.pad_sine + p.pad_tri + p.pad_saw).max(0.3);
            // bass sounds only under a layer that holds a chord (fades with the crossfade)
            let sounding = |layer: usize| if self.pad_count[layer] > 0 { 1.0 } else { 0.0 };
            let bass_level = sounding(self.pad_layer) * self.pad_mix + sounding(1 - self.pad_layer) * (1.0 - self.pad_mix);
            // enclosed space: extra reverb sends (BGM / SFX), longer + darker + wetter tail.
            // Delay lengths never change (no pitch wobble); only feedback, damping, wet.
            let cave_bgm_send = cave * p.cave_bgm_reverb_add;
            let cave_sfx_send = cave * p.cave_sfx_reverb_add;
            let room_base = p.reverb_room.clamp(0.0, 0.97);
            let room_add = p.cave_feedback_add.max(0.0) * cave * (0.35 + 0.65 * self.room_s);
            let room = (room_base + room_add).min(REVERB_FEEDBACK_CAP.max(room_base));
            let damp = (p.reverb_damp + p.cave_damping_shift * cave).clamp(0.0, 0.95);
            let wet = p.reverb_wet * (1.0 + cave * p.cave_reverb_wet_boost.max(0.0));
            let boost_gain = self.boost_s * g_sfx;
            let boost_pan = BOOST_CHORD_PAN.map(pan_gains);

            for frame in out[i..i + n].iter_mut() {
                let mut l = 0.0f32;
                let mut r = 0.0f32;
                let mut delay_send = 0.0f32;
                let mut rev_send = 0.0f32;
                // added in enclosed spaces, not scaled by the time-of-day send curve
                let mut cave_send = 0.0f32;

                // --- rolling (brown noise -> BP, AM at the rotation rate) ---
                if roll_gain > 1e-5 {
                    self.brown = (self.brown + 0.02 * self.rng.white()) / 1.02;
                    self.roll_am = wrap(self.roll_am + roll_am_rate * dt);
                    let (_, bp, _) = self.roll_svf.tick(self.brown * 3.5, &self.roll_c);
                    let roll = bp * roll_gain * (1.0 + p.roll_am_depth * sine(self.roll_am));
                    l += roll;
                    r += roll;
                    cave_send += roll * cave_sfx_send;
                }

                // --- wading: low noise band (250-700 Hz) and spray (1.5-4.5 kHz), silent at rest ---
                if wade_gain > 1e-5 || spray_gain > 1e-5 {
                    let wl = self.wade_svf[0].band(self.rng.white(), &self.wade_c) * wade_gain;
                    let wr = self.wade_svf[1].band(self.rng.white(), &self.wade_c) * wade_gain;
                    let sl = self.spray_svf[0].band(self.rng.white(), &self.spray_c) * spray_gain;
                    let sr = self.spray_svf[1].band(self.rng.white(), &self.spray_c) * spray_gain;
                    l += wl + sl;
                    r += wr + sr;
                    let mono = (wl + wr + sl + sr) * 0.5;
                    rev_send += mono * p.water_send;
                    cave_send += mono * cave_sfx_send;
                }

                // --- wind: low air + two resonant whistles (stereo) ---
                if wind_gain > 1e-5 {
                    let (air, _, _) = self.air_svf.tick(self.rng.white(), &self.air_c);
                    let mut wl = air * air_gain;
                    let mut wr = air * air_gain;
                    for k in 0..2 {
                        let nl = self.rng.white();
                        let nr = self.rng.white();
                        wl += self.whistle_svf[k][0].band(nl, &self.whistle_c[k][0]) * w_gain[k] * wind_gain;
                        wr += self.whistle_svf[k][1].band(nr, &self.whistle_c[k][1]) * w_gain[k] * wind_gain;
                    }
                    let mid = (wl + wr) * 0.5;
                    let side = (wl - wr) * 0.5 * p.wind_width;
                    l += mid + side;
                    r += mid - side;
                }

                // --- charge: sub + detuned root saws + fifth -> resonant LP, pulsing ---
                if charge_gain > 1e-5 {
                    let incs = [charge_f * 0.5, charge_f * detune, charge_f / detune, charge_f * 1.5];
                    for (ph, inc) in self.charge_ph.iter_mut().zip(incs.iter()) {
                        *ph = wrap(*ph + inc * dt);
                    }
                    let x = sine(self.charge_ph[0]) * p.charge_sub_gain
                        + 0.5 * (saw(self.charge_ph[1], incs[1] * dt) + saw(self.charge_ph[2], incs[2] * dt))
                        + tri(self.charge_ph[3]) * p.charge_fifth_gain;
                    let (lp, _, _) = self.charge_svf.tick(x * 0.5, &self.charge_c);
                    self.charge_pulse = wrap(self.charge_pulse + pulse_rate * dt);
                    let pulse = 1.0 - p.charge_pulse_depth * (0.5 + 0.5 * sine(self.charge_pulse));
                    let mut s = lp * pulse;
                    if shimmer > 1e-4 {
                        let (_, _, hp) = self.shimmer_svf.tick(self.rng.white(), &SvfCoef::new(6000.0, 0.7));
                        s += (hp * 0.3 + sine(wrap(self.charge_ph[1] * 4.0)) * 0.25) * shimmer;
                    }
                    l += s * charge_gain;
                    r += s * charge_gain;
                }

                // --- one-shots ---
                if g_sfx > 1e-5 {
                    for k in 0..MAX_SHOTS {
                        if self.shots[k].kind != ShotKind::Off {
                            let (sl, sr, send) = self.shots[k].tick(&mut self.rng, &p);
                            l += sl * g_sfx;
                            r += sr * g_sfx;
                            delay_send += send * 0.5 * g_sfx;
                            rev_send += send * g_sfx;
                            cave_send += (sl + sr) * 0.5 * g_sfx * cave_sfx_send;
                        }
                    }
                }

                // --- flight boost: bright air stream + chord shimmer (only while Energy burns) ---
                if boost_gain > 1e-5 {
                    let mut bl = self.boost_air_svf[0].band(self.rng.white(), &self.boost_air_c[0]) * self.boost_air_gain;
                    let mut br = self.boost_air_svf[1].band(self.rng.white(), &self.boost_air_c[1]) * self.boost_air_gain;
                    for k in 0..4 {
                        self.boost_ph[k] = wrap(self.boost_ph[k] + self.boost_freq[k] * dt);
                        let ph = self.boost_ph[k];
                        let x = (sine(ph) + 0.15 * tri(ph)) * self.boost_amp[k];
                        bl += x * boost_pan[k].0;
                        br += x * boost_pan[k].1;
                    }
                    l += bl * boost_gain;
                    r += br * boost_gain;
                    let mono = (bl + br) * 0.5 * boost_gain;
                    rev_send += mono * BOOST_SEND;
                    cave_send += mono * cave_sfx_send;
                }

                // --- BGM: chord pad (2 crossfading layers) + sub bass ---
                if bgm > 1e-5 {
                    let mut pl = 0.0f32;
                    let mut pr = 0.0f32;
                    for layer in 0..2 {
                        let lg = if layer == self.pad_layer { self.pad_mix } else { 1.0 - self.pad_mix };
                        let count = self.pad_count[layer];
                        if lg < 1e-4 || count == 0 {
                            continue;
                        }
                        for (vi, v) in self.pad[layer].iter_mut().enumerate().take(count) {
                            let ia = v.freq * pad_detune * dt;
                            let ib = v.freq / pad_detune * dt;
                            v.pa = wrap(v.pa + ia);
                            v.pb = wrap(v.pb + ib);
                            let osc = |ph: f32, inc: f32| {
                                sine(ph) * p.pad_sine + tri(ph) * p.pad_tri + saw(ph, inc) * p.pad_saw
                            };
                            let x = (osc(v.pa, ia) + osc(v.pb, ib)) * 0.5 * wave_norm * lg;
                            let spread = if count > 1 { vi as f32 / (count - 1) as f32 * 2.0 - 1.0 } else { 0.0 };
                            let (gl, gr) = pan_gains(spread * p.pad_width);
                            pl += x * gl;
                            pr += x * gr;
                        }
                    }
                    let (fl, _, _) = self.pad_svf[0].tick(pl, &self.pad_c);
                    let (fr, _, _) = self.pad_svf[1].tick(pr, &self.pad_c);
                    let (fl, _, _) = self.cave_svf[0].tick(fl, &self.cave_c);
                    let (fr, _, _) = self.cave_svf[1].tick(fr, &self.cave_c);
                    let pad_gain = p.pad_gain * bgm;
                    l += fl * pad_gain;
                    r += fr * pad_gain;
                    rev_send += (fl + fr) * pad_gain * p.pad_send;
                    cave_send += (fl + fr) * pad_gain * cave_bgm_send;
                    delay_send += (fl + fr) * pad_gain * p.pad_delay_send;

                    self.bass_phase = wrap(self.bass_phase + self.bass_freq * dt);
                    let bass = (sine(self.bass_phase) + p.bass_harmonic * sine(wrap(self.bass_phase * 2.0)))
                        * p.bass_gain
                        * bass_level
                        * bgm;
                    l += bass;
                    r += bass;
                }

                // --- master bus ---
                let (dl, dr) = self.delay.tick(delay_send, &p);
                l += dl * p.delay_mix;
                r += dr * p.delay_mix;
                let (rl, rr) = self.reverb.tick((rev_send * reverb_send + cave_send) * 0.06, room, damp);
                l += rl * wet;
                r += rr * wet;

                let mut o = [l, r];
                for (ch, v) in o.iter_mut().enumerate() {
                    // DC blocker (~20 Hz)
                    let y = *v - self.dc_x[ch] + 0.9974 * self.dc_y[ch];
                    self.dc_x[ch] = if v.is_finite() { *v } else { 0.0 };
                    self.dc_y[ch] = if y.is_finite() { y } else { 0.0 };
                    let g = self.dc_y[ch] * p.master_gain * self.master_vol;
                    self.peak_pre[ch] = self.peak_pre[ch].max(g.abs());
                    *v = (g * p.limiter_drive.max(0.1)).tanh(); // soft limiter, |out| < 1
                }
                *frame = o;
            }
            i += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound_params::PARAM_INFO;

    fn snap(world: u32, tod: f32) -> AudioSnapshot {
        AudioSnapshot { world, tod, focused: true, ..Default::default() }
    }

    fn render(s: &mut AudioSynth, st: &AudioSnapshot, seconds: f32) -> Vec<[f32; 2]> {
        let mut all = Vec::new();
        let mut block = [[0.0f32; 2]; 768];
        for _ in 0..(seconds * SAMPLE_RATE / 768.0) as usize {
            s.render_stereo(st, &mut block);
            all.extend_from_slice(&block);
        }
        all
    }

    fn rms(x: &[[f32; 2]]) -> f32 {
        (x.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>() / (2 * x.len().max(1)) as f32).sqrt()
    }

    fn assert_clean(out: &[[f32; 2]], what: &str) {
        for f in out {
            for v in f {
                assert!(v.is_finite(), "non-finite sample ({what})");
                assert!((-1.0..=1.0).contains(v), "out of range {v} ({what})");
            }
        }
    }

    /// Fire everything at once in a busy state.
    fn stress(s: &mut AudioSynth, world: u32, tod: f32, counter: &mut u32, seconds: f32) -> Vec<[f32; 2]> {
        let mut st = snap(world, tod);
        st.speed = 1000.0;
        st.grounded = true;
        st.charge = 1.0;
        *counter += 1;
        // wading every other call (the dry roll then gives way to it; the thud is cut)
        st.wet = (*counter % 2) as f32;
        st.boosting = !counter.is_multiple_of(3);
        st.events = [
            (*counter, 1.0),
            (*counter, 1.0),
            (*counter, 80.0),
            (*counter, 4.0),
            (*counter, world as f32),
            (*counter, 60.0),
            (*counter, 20.0),
            (*counter, 1.0),
        ];
        render(s, &st, seconds)
    }

    /// All worlds x all times of day, every SFX fired repeatedly, extreme speed.
    #[test]
    fn stays_finite_and_bounded_under_stress() {
        let mut s = AudioSynth::new();
        let mut counter = 0u32;
        for world in 0..3u32 {
            for tod_i in 0..=8 {
                let tod = tod_i as f32 * 0.5;
                for _ in 0..3 {
                    let out = stress(&mut s, world, tod, &mut counter, 0.4);
                    assert_clean(&out, &format!("world {world}, tod {tod}"));
                }
            }
        }
    }

    /// Every parameter at its min and at its max (one at a time, then all together).
    #[test]
    fn every_parameter_extreme_is_safe() {
        let mut counter = 0u32;
        for (i, info) in PARAM_INFO.iter().enumerate() {
            for v in [info.min, info.max] {
                let mut p = DEFAULT_PARAMS;
                p.set(i, v);
                let mut s = AudioSynth::new();
                s.set_params(&p);
                let out = stress(&mut s, (i % 3) as u32, (i % 5) as f32, &mut counter, 0.15);
                assert_clean(&out, &format!("{} = {v}", info.name));
            }
        }
        for pick_max in [false, true] {
            let mut p = DEFAULT_PARAMS;
            for (i, info) in PARAM_INFO.iter().enumerate() {
                p.set(i, if pick_max { info.max } else { info.min });
            }
            let mut s = AudioSynth::new();
            s.set_params(&p);
            for world in 0..3 {
                let out = stress(&mut s, world, 2.0, &mut counter, 0.5);
                assert_clean(&out, if pick_max { "all max" } else { "all min" });
            }
        }
    }

    /// Chord data the tool can produce: notes 0 / 127, transpose +-24, 20 / 300 BPM,
    /// steps far shorter than the crossfade, empty steps, under min / default / max params.
    #[test]
    fn extreme_chord_data_is_safe() {
        use crate::chord_data::ChordStep;
        const HI: [ChordStep; 3] = [
            ChordStep { beats: 0.0625, notes: [127, 126, 125, 124, 123, 122], count: 6 },
            ChordStep { beats: 0.001, notes: [0, 1, 2, 3, 4, 5], count: 6 },
            ChordStep { beats: 0.0, notes: [0; 6], count: 0 },
        ];
        const LO: [ChordStep; 2] = [
            ChordStep { beats: 0.0625, notes: [0, 7, 12, 127, 64, 60], count: 6 },
            ChordStep { beats: 64.0, notes: [24, 0, 0, 0, 0, 0], count: 1 },
        ];
        let mut counter = 0u32;
        for (bpm, transpose) in [(20.0, -24i8), (300.0, 24), (300.0, -24), (20.0, 24)] {
            let bgm = [
                WorldBgmData { bpm, transpose, steps: &HI },
                WorldBgmData { bpm, transpose, steps: &LO },
                WorldBgmData { bpm, transpose, steps: &[] },
            ];
            for pick in 0..3 {
                let mut p = DEFAULT_PARAMS;
                if pick < 2 {
                    for (i, info) in PARAM_INFO.iter().enumerate() {
                        p.set(i, if pick == 1 { info.max } else { info.min });
                    }
                }
                let mut s = AudioSynth::new();
                s.set_params(&p);
                s.set_bgm(&bgm);
                for world in [0u32, 1, 2, 0] {
                    let out = stress(&mut s, world, 4.0, &mut counter, 0.6);
                    assert_clean(&out, &format!("bpm {bpm}, transpose {transpose}, params {pick}, world {world}"));
                }
            }
        }
    }

    /// Fully enclosed huge space with every cave_* parameter at its extremes (and all other
    /// parameters at min / default / max): no runaway reverb, no NaN / Inf, output in [-1, 1].
    #[test]
    fn cave_extremes_are_safe() {
        let cave_idx: Vec<usize> = (0..PARAM_INFO.len()).filter(|&i| PARAM_INFO[i].group == "cave").collect();
        assert_eq!(cave_idx.len(), 7);
        let mut counter = 0u32;
        for base in 0..3 {
            for corner in 0..(1u32 << cave_idx.len()).min(16) {
                let mut p = DEFAULT_PARAMS;
                if base < 2 {
                    for (i, info) in PARAM_INFO.iter().enumerate() {
                        p.set(i, if base == 1 { info.max } else { info.min });
                    }
                }
                for (bit, &i) in cave_idx.iter().enumerate() {
                    let info = &PARAM_INFO[i];
                    // corners 0..15 cover every min / max combination of parameters 0..4;
                    // parameter k >= 4 follows parameter k % 4 (feedback add pairs with wet
                    // boost, damping shift with the BGM send, so max feedback meets min damping)
                    let hi = corner & (1 << (bit % 4)) != 0;
                    p.set(i, if hi { info.max } else { info.min });
                }
                let mut s = AudioSynth::new();
                s.set_params(&p);
                for (enc, room) in [(1.0, 1.0), (1.0, 0.0), (0.0, 0.5), (1.0, 1.0)] {
                    let mut st = snap(counter % 3, 4.0);
                    st.speed = 800.0;
                    st.grounded = true;
                    st.charge = 1.0;
                    st.enclosure = enc;
                    st.room_size = room;
                    counter += 1;
                    st.wet = (counter % 2) as f32;
                    st.events = [(counter, 1.0), (counter, 1.0), (counter, 80.0), (counter, 4.0), (counter, 0.0), (counter, 30.0), (counter, 8.0), (counter, 1.0)];
                    let out = render(&mut s, &st, 0.8);
                    assert_clean(&out, &format!("base {base}, corner {corner}, enc {enc}, room {room}"));
                }
                // let the tail ring out with nothing new: it must decay, not grow
                let st = AudioSnapshot { enclosure: 1.0, room_size: 1.0, ..snap(0, 4.0) };
                let mut tail = AudioSynth::new();
                tail.set_params(&p);
                let _ = render(&mut tail, &st, 0.5);
                let a = rms(&render(&mut tail, &st, 2.0));
                let b = rms(&render(&mut tail, &st, 2.0));
                assert!(b <= a * 1.5 + 1e-4, "reverb growing: {a} -> {b} (base {base}, corner {corner})");
            }
        }
        // non-finite inputs from a broken probe are ignored
        let mut s = AudioSynth::new();
        let st = AudioSnapshot { enclosure: f32::NAN, room_size: f32::INFINITY, ..snap(0, 1.0) };
        assert_clean(&render(&mut s, &st, 0.5), "NaN enclosure");
    }

    /// The enclosure audibly changes the space: longer / louder reverb tail after an impact,
    /// quieter wind.
    #[test]
    fn enclosure_changes_reverb_and_wind() {
        let tail_energy = |enc: f32| {
            let mut s = AudioSynth::new();
            let mut st = AudioSnapshot { enclosure: enc, room_size: 0.8, mix_mute: MIX_BGM, ..snap(0, 2.0) };
            let _ = render(&mut s, &st, 1.0);
            st.events[AudioEvent::Impact as usize] = (1, 25.0);
            let out = render(&mut s, &st, 2.0);
            rms(&out[out.len() / 2..]) // 1..2 s after the hit: reverb only
        };
        let (open, cave) = (tail_energy(0.0), tail_energy(1.0));
        assert!(cave > open * 2.0, "reverb tail open {open} vs enclosed {cave}");

        let wind = |enc: f32| {
            let mut s = AudioSynth::new();
            let st = AudioSnapshot { enclosure: enc, speed: 600.0, mix_mute: MIX_BGM | MIX_ROLL, ..snap(0, 2.0) };
            let _ = render(&mut s, &st, 1.0);
            rms(&render(&mut s, &st, 1.0))
        };
        let (w_open, w_cave) = (wind(0.0), wind(1.0));
        assert!(w_cave < w_open * 0.8, "wind open {w_open} vs enclosed {w_cave}");
    }

    #[test]
    fn mute_fades_to_silence() {
        let mut s = AudioSynth::new();
        let mut st = snap(1, 2.0);
        st.speed = 300.0;
        st.grounded = true;
        assert!(rms(&render(&mut s, &st, 2.0)[48_000..]) > 1e-3, "not audible before mute");
        st.muted = true;
        let out = render(&mut s, &st, 1.0);
        let tail = &out[out.len() - 4_800..];
        assert!(tail.iter().all(|f| f[0].abs() < 1e-4 && f[1].abs() < 1e-4), "mute did not silence");
        st.muted = false;
        st.focused = false;
        let out = render(&mut s, &st, 3.0);
        assert!(rms(&out[out.len() - 4_800..]) < 1e-4, "focus loss did not silence");
    }

    /// Firing an event adds clear energy compared to an identical synth without it.
    #[test]
    fn events_are_audible() {
        for i in [0usize, 1, 3] {
            let mut a = AudioSynth::new();
            let mut b = AudioSynth::new();
            let base = snap(0, 1.0);
            render(&mut a, &base, 0.5);
            render(&mut b, &base, 0.5);
            let mut ev = base;
            ev.events[i] = (1, 1.0);
            let ra = render(&mut a, &ev, 0.4);
            let rb = render(&mut b, &base, 0.4);
            let diff: Vec<[f32; 2]> = ra.iter().zip(rb.iter()).map(|(x, y)| [x[0] - y[0], x[1] - y[1]]).collect();
            assert!(rms(&diff) > 0.01, "event {i} not audible (diff rms {})", rms(&diff));
        }
    }

    /// The water's sounds: the splash and the exit are clearly audible, then die away to silence
    /// (reverb tail included); the wading is silent at rest and audible on the move, where the
    /// dry roll gives way to it; a landing in the water loses its dry thud; nothing non-finite
    /// or out of range, whatever the inputs
    #[test]
    fn water_sounds() {
        // (everything but the one-shots silenced)
        let quiet = AudioSnapshot { mix_mute: MIX_BGM | MIX_WIND | MIX_CHARGE | MIX_ROLL, ..snap(0, 2.0) };
        for (i, v) in [(AudioEvent::WaterEntry as usize, 2.0f32), (AudioEvent::WaterEntry as usize, 20.0), (AudioEvent::WaterExit as usize, 3.0)] {
            let mut s = AudioSynth::new();
            let _ = render(&mut s, &quiet, 0.3);
            let mut st = quiet;
            st.events[i] = (1, v);
            let hit = render(&mut s, &st, 0.4);
            assert_clean(&hit, "splash");
            assert!(rms(&hit) > 0.01, "event {i} at {v} m/s not audible: {}", rms(&hit));
            let tail = render(&mut s, &st, 6.0);
            assert_clean(&tail, "splash tail");
            let last = &tail[tail.len() - 4_800..];
            assert!(rms(last) < 1e-4, "event {i}: still {} after 6 s", rms(last));
        }
        // wading: the roll part alone (wet), at rest and on the move
        let wade = |speed: f32, wet: f32, p: &SoundParams| {
            let mut s = AudioSynth::new();
            s.set_params(p);
            let st = AudioSnapshot { speed, grounded: true, wet, mix_mute: MIX_BGM | MIX_WIND | MIX_CHARGE | MIX_SFX, ..snap(0, 2.0) };
            let _ = render(&mut s, &st, 1.5);
            let out = render(&mut s, &st, 1.0);
            assert_clean(&out, "wading");
            rms(&out)
        };
        assert!(wade(0.0, 1.0, &DEFAULT_PARAMS) < 1e-5, "wading audible at rest");
        assert!(wade(6.0, 1.0, &DEFAULT_PARAMS) > 0.01, "wading not audible on the move");
        // in the water the dry roll is gone: with the wading's own gains at 0, silence
        let mut no_wade = DEFAULT_PARAMS;
        no_wade.wade_gain = 0.0;
        no_wade.wade_spray_gain = 0.0;
        assert!(wade(6.0, 0.0, &no_wade) > 0.01, "dry roll not audible");
        assert!(wade(6.0, 1.0, &no_wade) < 1e-4, "dry roll still audible in the water");
        // a landing in the water: the thud cut down
        let thud = |wet: f32| {
            let mut s = AudioSynth::new();
            let mut st = AudioSnapshot { wet, ..quiet };
            let _ = render(&mut s, &st, 0.3);
            st.events[AudioEvent::Impact as usize] = (1, 25.0);
            rms(&render(&mut s, &st, 0.3))
        };
        let (dry, wet) = (thud(0.0), thud(1.0));
        assert!(dry > 0.01 && wet < dry * 0.3, "landing thud dry {dry} vs in water {wet}");
        // broken inputs
        let mut s = AudioSynth::new();
        let mut st = AudioSnapshot { wet: f32::NAN, speed: 5.0, grounded: true, ..snap(0, 2.0) };
        st.events[AudioEvent::WaterEntry as usize] = (1, f32::INFINITY);
        st.events[AudioEvent::WaterExit as usize] = (1, f32::NAN);
        assert_clean(&render(&mut s, &st, 1.0), "NaN water inputs");
    }

    /// Solo / mute bits silence a part.
    #[test]
    fn mix_mute_silences_parts() {
        let mut s = AudioSynth::new();
        let mut st = snap(0, 1.0);
        st.mix_mute = MIX_ROLL | MIX_WIND | MIX_CHARGE | MIX_SFX | MIX_BGM;
        st.speed = 500.0;
        st.grounded = true;
        st.charge = 1.0;
        let out = render(&mut s, &st, 2.0);
        assert!(rms(&out[out.len() - 9_600..]) < 1e-3, "all parts muted but still audible");
    }

    /// exp/fpv-elytra: a glide at 220 m/s (no ground contact) in every world stays finite, in
    /// range and steady (no pumping between 0.25 s windows); nonsense speeds stay safe too
    #[test]
    fn top_flight_speed_is_safe() {
        for world in 0..3u32 {
            let mut s = AudioSynth::new();
            let mut st = snap(world, 1.0);
            st.grounded = false;
            st.speed = 60.0;
            assert_clean(&render(&mut s, &st, 0.5), "60 m/s glide");
            st.speed = 220.0;
            let out = render(&mut s, &st, 3.0);
            assert_clean(&out, &format!("world {world}, 220 m/s"));
            let win = (0.25 * SAMPLE_RATE) as usize;
            let rms_w: Vec<f32> = out[out.len() / 3..].chunks(win).filter(|c| c.len() == win).map(rms).collect();
            let mean = rms_w.iter().sum::<f32>() / rms_w.len() as f32;
            let (lo, hi) = rms_w.iter().fold((f32::MAX, 0.0f32), |(l, h), &r| (l.min(r), h.max(r)));
            eprintln!("world {world} at 220 m/s: rms {mean:.4} ({lo:.4} .. {hi:.4})");
            assert!(mean > 1e-4 && hi < mean * 2.0 && lo > mean * 0.5, "world {world}: {rms_w:?}");
            for speed in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e9] {
                st.speed = speed;
                assert_clean(&render(&mut s, &st, 0.2), &format!("speed {speed}"));
            }
        }
    }

    /// Only the one-shots and the flight boost: roll, wind, charge and BGM muted
    fn sfx_only(world: u32, speed: f32) -> AudioSnapshot {
        let mut st = snap(world, 1.0);
        st.mix_mute = MIX_ROLL | MIX_WIND | MIX_CHARGE | MIX_BGM;
        st.speed = speed;
        st
    }

    fn peak(x: &[[f32; 2]]) -> f32 {
        x.iter().fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()))
    }

    /// Largest sample-to-sample step (a click shows as one far above the signal's own)
    fn max_step(x: &[[f32; 2]]) -> f32 {
        x.windows(2).fold(0.0f32, |m, w| m.max((w[1][0] - w[0][0]).abs()).max((w[1][1] - w[0][1]).abs()))
    }

    /// High-frequency share: rms of the first difference over the rms
    fn brightness(x: &[[f32; 2]]) -> f32 {
        let d: Vec<[f32; 2]> = x.windows(2).map(|w| [w[1][0] - w[0][0], w[1][1] - w[0][1]]).collect();
        rms(&d) / rms(x).max(1e-9)
    }

    /// exp/fpv-elytra, the flight tap: clearly audible and clean in every world, then gone
    /// (reverb included); hammered presses (one per 16 ms block) never come near clipping
    #[test]
    fn flight_tap_rings_then_dies_away() {
        for world in 0..3u32 {
            let mut s = AudioSynth::new();
            let mut st = sfx_only(world, 80.0);
            render(&mut s, &st, 1.0);
            let quiet = rms(&render(&mut s, &st, 0.2));
            st.events[AudioEvent::FlightTap as usize] = (1, 1.0);
            let out = render(&mut s, &st, 0.5);
            assert_clean(&out, "tap");
            let (pk, r) = (peak(&out), rms(&out));
            let tail = render(&mut s, &st, 2.5);
            let end = rms(&tail[tail.len() - 9_600..]);
            eprintln!("world {world} flight tap: peak {pk:.4}, rms {r:.4} (before {quiet:.6}, 3 s on {end:.6})");
            assert!(quiet < 1e-4 && pk > 0.03 && r > 0.005, "world {world}: tap {pk} / {r} over {quiet}");
            assert!(end < 1e-4, "world {world}: the tap does not die away ({end})");
        }
        let mut s = AudioSynth::new();
        let mut st = sfx_only(0, 80.0);
        render(&mut s, &st, 1.0);
        let mut block = [[0.0f32; 2]; 768];
        let mut worst = 0.0f32;
        for i in 0..125u32 {
            st.events[AudioEvent::FlightTap as usize] = (i + 1, 1.0);
            s.render_stereo(&st, &mut block);
            assert_clean(&block, "hammered taps");
            worst = worst.max(s.peak_pre[0]).max(s.peak_pre[1]);
        }
        eprintln!("flight taps hammered for 2 s: peak before the limiter {worst:.3}");
        assert!(worst < 0.5, "hammered taps pile up: {worst}");
    }

    /// exp/fpv-elytra, the boost loop: silent unless `boosting` (the game sends it only while
    /// Energy burns), audible and clean while on, brighter at 220 than at 60 m/s, eased out
    /// with no click in ~0.1 s when it stops (Energy gone, LMB up, landing), silenced by mute
    #[test]
    fn flight_boost_loop_only_while_burning() {
        let mut s = AudioSynth::new();
        let mut st = sfx_only(1, 150.0);
        render(&mut s, &st, 1.0);
        let off = rms(&render(&mut s, &st, 0.5));
        st.boosting = true;
        let on_all = render(&mut s, &st, 1.0);
        assert_clean(&on_all, "boost");
        let steady = &on_all[24_000..];
        let on = rms(steady);
        st.boosting = false;
        let release = render(&mut s, &st, 0.15);
        assert_clean(&release, "boost release");
        let late = rms(&release[4_800..]);
        let after = render(&mut s, &st, 1.0);
        let end = rms(&after[after.len() - 9_600..]);
        eprintln!(
            "boost loop at 150 m/s: off {off:.6}, on {on:.4} (peak {:.4}), 0.10 s after the stop {late:.5}, 1.15 s after {end:.6}; steps {:.4} steady / {:.4} release",
            peak(steady),
            max_step(steady),
            max_step(&release)
        );
        assert!(off < 1e-4 && on > 0.01, "boost {on} over {off}");
        assert!(max_step(&release) <= max_step(steady) * 1.2, "a click at the stop");
        assert!(late < on * 0.05 && end < 1e-4, "not faded: {late} / {end}");

        let loop_at = |speed: f32| {
            let mut s = AudioSynth::new();
            let mut st = sfx_only(1, speed);
            st.boosting = true;
            let out = render(&mut s, &st, 1.5);
            brightness(&out[24_000..])
        };
        let (slow, fast) = (loop_at(60.0), loop_at(220.0));
        eprintln!("boost brightness: 60 m/s {slow:.3}, 220 m/s {fast:.3}");
        assert!(fast > slow * 1.15, "no brighter with speed: {slow} -> {fast}");

        st.boosting = true;
        render(&mut s, &st, 0.5);
        st.muted = true;
        let m = render(&mut s, &st, 0.5);
        assert!(m[m.len() - 4_800..].iter().all(|f| f[0].abs() < 1e-4 && f[1].abs() < 1e-4), "mute did not silence the boost");
    }
}
