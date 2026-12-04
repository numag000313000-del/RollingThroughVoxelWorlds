//! Audio output: WinMM waveOut on a dedicated thread (48 kHz, stereo, 16-bit PCM,
//! 3 x 768-frame buffers, CALLBACK_EVENT). The game thread talks to it only through
//! atomics (`AudioShared`); the audio thread never locks and never allocates per block.
//! If no device can be opened the game keeps running silently.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
    waveOutWrite, CALLBACK_EVENT, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM, WAVE_MAPPER,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetThreadPriority, WaitForSingleObject, THREAD_PRIORITY_HIGHEST,
};

use crate::chord_data::WorldBgmData;
use crate::sound_params::SoundParams;
use crate::synth::{AudioEvent, AudioSnapshot, AudioSynth, EVENT_COUNT, SAMPLE_RATE};

const CHANNELS: u16 = 2;
const BUFFER_FRAMES: usize = 768; // 16 ms
const BUFFER_COUNT: usize = 3;
const WHDR_DONE: u32 = 0x0000_0001;

fn f32_bits(v: f32) -> u32 {
    v.to_bits()
}

/// Lock-free state shared between the game thread and the audio thread.
pub struct AudioShared {
    speed: AtomicU32,
    grounded: AtomicBool,
    charge: AtomicU32,
    world: AtomicU32,
    tod: AtomicU32,
    enclosure: AtomicU32,
    room_size: AtomicU32,
    wet: AtomicU32,
    /// The flight's boost burning Energy (its loop)
    boosting: AtomicBool,
    muted: AtomicBool,
    focused: AtomicBool,
    event_count: [AtomicU32; EVENT_COUNT],
    event_strength: [AtomicU32; EVENT_COUNT],
    stop: AtomicBool,
    /// Parts to silence (synth::MIX_* bits), tools/sound_lab solo / mute
    mix_mute: AtomicU32,
    /// Peak level per channel of the last block, before the limiter (meters)
    peak: [AtomicU32; 2],
    /// Live-tuning slot (tools/sound_lab only). The audio thread looks at it only when a
    /// version counter changes, and then only with try_lock, so it never blocks; the game
    /// never writes it.
    tuning: Mutex<Tuning>,
    params_version: AtomicU32,
    bgm_version: AtomicU32,
}

struct Tuning {
    params: Option<SoundParams>,
    bgm: Option<[WorldBgmData; 3]>,
}

impl AudioShared {
    fn new() -> Self {
        AudioShared {
            speed: AtomicU32::new(0),
            grounded: AtomicBool::new(false),
            charge: AtomicU32::new(0),
            world: AtomicU32::new(0),
            tod: AtomicU32::new(0),
            enclosure: AtomicU32::new(0),
            room_size: AtomicU32::new(0.5f32.to_bits()),
            wet: AtomicU32::new(0),
            boosting: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            focused: AtomicBool::new(true),
            event_count: std::array::from_fn(|_| AtomicU32::new(0)),
            event_strength: std::array::from_fn(|_| AtomicU32::new(0)),
            stop: AtomicBool::new(false),
            mix_mute: AtomicU32::new(0),
            peak: [AtomicU32::new(0), AtomicU32::new(0)],
            tuning: Mutex::new(Tuning { params: None, bgm: None }),
            params_version: AtomicU32::new(0),
            bgm_version: AtomicU32::new(0),
        }
    }

    fn snapshot(&self) -> AudioSnapshot {
        let f = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        let mut events = [(0u32, 0.0f32); EVENT_COUNT];
        for (i, e) in events.iter_mut().enumerate() {
            // strength is written before the counter is bumped (Release / Acquire)
            let count = self.event_count[i].load(Ordering::Acquire);
            *e = (count, f(&self.event_strength[i]));
        }
        AudioSnapshot {
            speed: f(&self.speed),
            grounded: self.grounded.load(Ordering::Relaxed),
            charge: f(&self.charge),
            world: self.world.load(Ordering::Relaxed),
            tod: f(&self.tod),
            muted: self.muted.load(Ordering::Relaxed),
            focused: self.focused.load(Ordering::Relaxed),
            mix_mute: self.mix_mute.load(Ordering::Relaxed),
            enclosure: f(&self.enclosure),
            room_size: f(&self.room_size),
            wet: f(&self.wet),
            events,
            boosting: self.boosting.load(Ordering::Relaxed),
        }
    }
}

/// Continuous game state pushed to the audio thread every frame.
pub struct AudioState {
    pub speed: f32,
    pub grounded: bool,
    pub charge: f32,
    pub world: u32,
    pub tod: f32,
    pub focused: bool,
    /// acoustics::AcousticProbe output (0 open .. 1 enclosed / 0 tight .. 1 huge)
    pub enclosure: f32,
    pub room_size: f32,
    /// How deep the ball wades in water (src/water.rs wading): 0 dry .. 1
    pub wet: f32,
}

pub struct Audio {
    shared: Arc<AudioShared>,
    thread: Option<JoinHandle<()>>,
    /// false: no output device (silent mode). Shown by tools/sound_lab and the development
    /// title; the release game plays on silently.
    #[allow(dead_code)]
    pub device_ok: bool,
}

impl Audio {
    pub fn start() -> Audio {
        let shared = Arc::new(AudioShared::new());
        let (tx, rx) = mpsc::channel();
        let s2 = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || audio_thread(s2, tx))
            .ok();
        let device_ok = thread.is_some() && rx.recv().unwrap_or(false);
        Audio { shared, thread, device_ok }
    }

    pub fn set_state(&self, s: &AudioState) {
        let sh = &self.shared;
        sh.speed.store(f32_bits(s.speed), Ordering::Relaxed);
        sh.grounded.store(s.grounded, Ordering::Relaxed);
        sh.charge.store(f32_bits(s.charge), Ordering::Relaxed);
        sh.world.store(s.world, Ordering::Relaxed);
        sh.tod.store(f32_bits(s.tod), Ordering::Relaxed);
        sh.focused.store(s.focused, Ordering::Relaxed);
        sh.enclosure.store(f32_bits(s.enclosure), Ordering::Relaxed);
        sh.room_size.store(f32_bits(s.room_size), Ordering::Relaxed);
        sh.wet.store(f32_bits(s.wet), Ordering::Relaxed);
    }

    /// The flight's boost loop on / off (on only while it burns Energy). Separate from
    /// `AudioState`, which tools/sound_lab builds field by field (it never flies).
    #[allow(dead_code)]
    pub fn set_flight_boost(&self, on: bool) {
        self.shared.boosting.store(on, Ordering::Relaxed);
    }

    pub fn trigger(&self, event: AudioEvent, strength: f32) {
        let i = event as usize;
        self.shared.event_strength[i].store(f32_bits(strength), Ordering::Relaxed);
        self.shared.event_count[i].fetch_add(1, Ordering::Release);
    }

    /// Toggle mute; returns the new state.
    pub fn toggle_mute(&self) -> bool {
        !self.shared.muted.fetch_xor(true, Ordering::Relaxed)
    }

    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }
}

/// Live-tuning API used by tools/sound_lab (the game ships with the compiled-in defaults).
#[allow(dead_code)]
impl Audio {
    pub fn set_params(&self, p: &SoundParams) {
        if let Ok(mut t) = self.shared.tuning.lock() {
            t.params = Some(*p);
        }
        self.shared.params_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_bgm(&self, worlds: &[WorldBgmData; 3]) {
        if let Ok(mut t) = self.shared.tuning.lock() {
            t.bgm = Some(*worlds);
        }
        self.shared.bgm_version.fetch_add(1, Ordering::Release);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_mix_mute(&self, bits: u32) {
        self.shared.mix_mute.store(bits, Ordering::Relaxed);
    }

    /// Pre-limiter peak (L, R) of the most recent block
    pub fn peaks(&self) -> (f32, f32) {
        let f = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        (f(&self.shared.peak[0]), f(&self.shared.peak[1]))
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn audio_thread(shared: Arc<AudioShared>, ready: mpsc::Sender<bool>) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let Ok(event) = CreateEventW(None, false, false, None) else {
            let _ = ready.send(false);
            return;
        };

        let block_align = CHANNELS * 2;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * block_align as u32,
            nBlockAlign: block_align,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut hwo = HWAVEOUT::default();
        let rc = waveOutOpen(Some(&mut hwo), WAVE_MAPPER, &format, event.0 as usize, 0, CALLBACK_EVENT);
        if rc != 0 {
            // no device / format refused: silent mode
            let _ = CloseHandle(event);
            let _ = ready.send(false);
            return;
        }
        let _ = ready.send(true);

        // Buffers and headers live for the whole thread (addresses must stay stable)
        let mut pcm: Vec<Vec<i16>> = (0..BUFFER_COUNT).map(|_| vec![0i16; BUFFER_FRAMES * CHANNELS as usize]).collect();
        let mut headers: Vec<WAVEHDR> = (0..BUFFER_COUNT).map(|_| WAVEHDR::default()).collect();
        let hdr_size = std::mem::size_of::<WAVEHDR>() as u32;
        let mut synth = AudioSynth::new();
        let mut block = [[0.0f32; 2]; BUFFER_FRAMES];

        let (mut seen_params, mut seen_bgm) = (0u32, 0u32);
        let mut fill = |synth: &mut AudioSynth, buf: &mut [i16]| {
            // Live tuning (tools/sound_lab): non-blocking pick-up of new params / chords
            let pv = shared.params_version.load(Ordering::Acquire);
            let bv = shared.bgm_version.load(Ordering::Acquire);
            if pv != seen_params || bv != seen_bgm {
                if let Ok(t) = shared.tuning.try_lock() {
                    if let (true, Some(p)) = (pv != seen_params, t.params) {
                        synth.set_params(&p);
                    }
                    if let (true, Some(b)) = (bv != seen_bgm, t.bgm) {
                        synth.set_bgm(&b);
                    }
                    seen_params = pv;
                    seen_bgm = bv;
                }
            }
            synth.render_stereo(&shared.snapshot(), &mut block);
            shared.peak[0].store(synth.peak_pre[0].to_bits(), Ordering::Relaxed);
            shared.peak[1].store(synth.peak_pre[1].to_bits(), Ordering::Relaxed);
            for (dst, f) in buf.as_chunks_mut::<2>().0.iter_mut().zip(block.iter()) {
                dst[0] = (f[0].clamp(-1.0, 1.0) * 32767.0) as i16;
                dst[1] = (f[1].clamp(-1.0, 1.0) * 32767.0) as i16;
            }
        };

        for (h, buf) in headers.iter_mut().zip(pcm.iter_mut()) {
            h.lpData = windows::core::PSTR(buf.as_mut_ptr() as *mut u8);
            h.dwBufferLength = (buf.len() * 2) as u32;
            waveOutPrepareHeader(hwo, h, hdr_size);
        }
        for i in 0..BUFFER_COUNT {
            fill(&mut synth, &mut pcm[i]);
            waveOutWrite(hwo, &mut headers[i], hdr_size);
        }

        while !shared.stop.load(Ordering::Relaxed) {
            WaitForSingleObject(event, 50);
            for i in 0..BUFFER_COUNT {
                // WAVEHDR is packed and written by the driver: read the flags through a raw
                // pointer (the header escaped to FFI, so the compiler cannot cache it)
                let hp: *const WAVEHDR = &headers[i];
                let flags = std::ptr::read_unaligned(std::ptr::addr_of!((*hp).dwFlags));
                if flags & WHDR_DONE != 0 {
                    fill(&mut synth, &mut pcm[i]);
                    waveOutWrite(hwo, &mut headers[i], hdr_size);
                }
            }
        }

        waveOutReset(hwo);
        for h in headers.iter_mut() {
            waveOutUnprepareHeader(hwo, h, hdr_size);
        }
        waveOutClose(hwo);
        let _ = CloseHandle(event);
    }
}
