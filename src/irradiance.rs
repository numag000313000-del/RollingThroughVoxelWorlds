//! The irradiance volume over time-of-day changes: three sets of the volume.
//!
//!  shown  - the converged volume of the current time of day; never written while on screen
//!  a, b   - the other two: the next time of day is built there in the background, from
//!           scratch, stage by stage (each stage reads one set and writes the other), a few
//!           probe columns per frame. When it is done it waits there ("ready").
//!
//! A time-of-day change whose volume is ready cross-fades the whole screen to it in step with
//! the sky (TIME_TRANSITION_DURATION, the same ease), then the ready set becomes the shown one
//! and the build of the time of day after it starts. A change that arrives before its volume
//! is ready (just after a world load, quick key presses, two shards at once) keeps showing the
//! old volume, finishes the build at BOOST x the pace and then fades in over LATE_FADE_S.
//! Nothing half-built is ever on screen, and once the next volume is ready nothing is
//! dispatched at all.

use crate::d3d12::{IRR_D, IRR_W};
use crate::world::TIME_TRANSITION_DURATION;

/// CSUpdateIrradiance: hits read the previous stage's volume (the next bounce)
pub const MODE_READ_PREV: u32 = 1;
/// CSUpdateIrradiance: IRR_RAYS_DENSE (64) rays instead of IRR_RAYS_BAKE (16)
pub const MODE_DENSE_RAYS: u32 = 2;


/// Time-of-day phases (world::TIME_PHASES)
const PHASES: usize = 5;
/// Probe columns (4 x 4 probes, the full height) along X and Z
const COLS_X: u32 = IRR_W / 4;
const COLS_Z: u32 = IRR_D / 4;
pub const COLUMNS: u32 = COLS_X * COLS_Z;
/// Build pace while a time-of-day change waits for its volume
pub const BOOST: u32 = 8;
/// Fade when the volume became ready only after the sky had started to change
pub const LATE_FADE_S: f32 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    Update,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub kernel: Kernel,
    pub mode: u32,
    /// Probe columns per frame at the normal background pace (a power of two). Sized so a
    /// frame stays at ~0.4 ms in World 1 (the dearest): a 16-ray column is ~0.09 ms there,
    /// a 64-ray one ~0.36 ms, a smoothing column ~0.015 ms.
    pub columns: u32,
}

/// IRR_RAYS_BAKE / IRR_RAYS_DENSE in the shader
pub const RAYS: u32 = 16;
pub const RAYS_DENSE: u32 = 64;

impl Stage {
    /// Rays per probe (CSUpdateIrradiance runs one thread per ray)
    pub fn rays(&self) -> u32 {
        if self.mode & MODE_DENSE_RAYS != 0 { RAYS_DENSE } else { RAYS }
    }
}

/// A volume from scratch: 3 gather passes (each one more bounce, the last one with 64 rays),
/// then two smoothing passes. The same at a world load and in the background.
pub const STAGES: [Stage; 5] = [
    Stage { kernel: Kernel::Update, mode: 0, columns: 4 },
    Stage { kernel: Kernel::Update, mode: MODE_READ_PREV, columns: 4 },
    Stage { kernel: Kernel::Update, mode: MODE_READ_PREV | MODE_DENSE_RAYS, columns: 1 },
    Stage { kernel: Kernel::Smooth, mode: 0, columns: 32 },
    Stage { kernel: Kernel::Smooth, mode: 0, columns: 32 },
];

/// One dispatch of a build stage: probes x0 .. x0 + nx, all Y, z0 .. z0 + nz
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub stage: Stage,
    /// Index of the stage in STAGES
    pub step: usize,
    /// Set the stage reads (the previous stage's output; unused by the first)
    pub read: usize,
    pub write: usize,
    pub x0: u32,
    pub nx: u32,
    pub z0: u32,
    pub nz: u32,
    /// Time of day the volume is built for (its sun and sky)
    pub phase: usize,
}

impl Chunk {
    /// Root constants of CSUpdateIrradiance / CSSmoothIrradiance
    pub fn consts(&self) -> [u32; 4] {
        [self.z0, self.x0, self.stage.mode, self.nz | (self.nx << 8)]
    }
}

/// Chunk `i` of a stage split into `cols` columns per chunk (`cols` a power of two)
fn chunk_region(cols: u32, i: u32) -> (u32, u32, u32, u32) {
    if cols < COLS_X {
        let per_row = COLS_X / cols;
        (i % per_row * cols * 4, cols * 4, i / per_row * 4, 4)
    } else {
        let rows = cols / COLS_X;
        (0, IRR_W, i * rows * 4, rows * 4)
    }
}

/// The chunks of a whole build at `pace` x the normal chunk size (COLUMNS: one per stage)
pub fn build_chunks(pace: u32) -> impl Iterator<Item = (usize, (u32, u32, u32, u32))> {
    STAGES.iter().enumerate().flat_map(move |(s, st)| {
        let cols = (st.columns * pace).min(COLUMNS);
        (0..COLUMNS / cols).map(move |i| (s, chunk_region(cols, i)))
    })
}

/// What the shading reads this frame: `cur` faded toward `next` by `blend`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub cur: usize,
    pub next: usize,
    pub blend: f32,
}

#[derive(Clone, Copy, Debug)]
struct Build {
    phase: usize,
    stage: usize,
    chunk: u32,
    /// Stage s writes `a` for even s, `b` for odd s (and reads the other)
    a: usize,
    b: usize,
}

impl Build {
    fn write_set(&self, stage: usize) -> usize {
        if stage.is_multiple_of(2) { self.a } else { self.b }
    }
}

#[derive(Clone, Copy, Debug)]
struct Fade {
    set: usize,
    phase: usize,
    /// Linear progress 0..1 (shown eased, like the sky)
    progress: f32,
    duration: f32,
}

pub struct IrrScheduler {
    shown: usize,
    shown_phase: usize,
    ready: Option<(usize, usize)>,
    build: Option<Build>,
    fade: Option<Fade>,
    /// Target phase of the previous frame (a change this frame starts an in-step fade)
    last_target: usize,
    /// Chunk size multiplier of the world (cheaper worlds take bigger chunks)
    pace: u32,
}

fn smooth01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl IrrScheduler {
    /// After a world load: `shown` holds the converged volume of `phase`
    pub fn new(shown: usize, phase: usize, pace: u32) -> Self {
        // (chunk sizes stay powers of two)
        let pace = pace.max(1).next_power_of_two();
        IrrScheduler { shown, shown_phase: phase, ready: None, build: None, fade: None, last_target: phase, pace }
    }

    fn free_pair(&self) -> (usize, usize) {
        let mut f = (0..3).filter(|&s| s != self.shown);
        (f.next().unwrap(), f.next().unwrap())
    }

    fn start_build(&mut self, phase: usize) {
        self.ready = None;
        let (a, b) = self.free_pair();
        self.build = Some(Build { phase, stage: 0, chunk: 0, a, b });
    }

    /// This frame's build dispatch (None: nothing to do) and what the shading reads.
    /// `target`: the time of day the sky is at or heading to; `dt`: simulation time step.
    pub fn next(&mut self, target: usize, dt: f32) -> (Option<Chunk>, Display) {
        let changed = target != self.last_target;
        self.last_target = target;

        // 1. the cross-fade in progress (sped up if the target moved on meanwhile)
        if let Some(f) = &mut self.fade {
            if target != f.phase {
                f.duration = f.duration.min(LATE_FADE_S);
            }
            f.progress = (f.progress + dt / f.duration).min(1.0);
            // (a hair under 1: the float sum of the steps; the sky ends that frame too)
            if f.progress >= 1.0 - 1e-4 {
                self.shown = f.set;
                self.shown_phase = f.phase;
                self.fade = None;
            }
        }

        // 2. what to fade to / build next (no building while two sets are on screen)
        let mut boost = false;
        if self.fade.is_none() {
            if target != self.shown_phase {
                match self.ready {
                    Some((set, phase)) if phase == target => {
                        self.ready = None;
                        let duration = if changed { TIME_TRANSITION_DURATION } else { LATE_FADE_S };
                        // the fade starts this frame, in step with the sky (which also moved by dt)
                        self.fade = Some(Fade { set, phase, progress: (dt / duration).min(1.0), duration });
                    }
                    _ => {
                        if self.build.is_none_or(|b| b.phase != target) {
                            self.start_build(target);
                        }
                        boost = true;
                    }
                }
            } else {
                let want = (self.shown_phase + 1) % PHASES;
                let have = self.ready.is_some_and(|(_, p)| p == want);
                if !have && self.build.is_none_or(|b| b.phase != want) {
                    self.start_build(want);
                }
            }
        }

        // 3. one chunk of the build
        let mut work = None;
        if self.fade.is_none() {
            if let Some(b) = &mut self.build {
                let st = STAGES[b.stage];
                let mut cols = (st.columns * self.pace * if boost { BOOST } else { 1 }).min(COLUMNS);
                // b.chunk: columns of the stage done (row-major, X fastest). After a pace
                // change mid-stage, smaller chunks until the bigger grid lines up again.
                while !b.chunk.is_multiple_of(cols) {
                    cols /= 2;
                }
                let (x0, nx, z0, nz) = chunk_region(cols, b.chunk / cols);
                let write = b.write_set(b.stage);
                let read = if write == b.a { b.b } else { b.a };
                work = Some(Chunk { stage: st, step: b.stage, read, write, x0, nx, z0, nz, phase: b.phase });
                b.chunk += cols;
                if b.chunk >= COLUMNS {
                    b.chunk = 0;
                    b.stage += 1;
                    if b.stage == STAGES.len() {
                        self.ready = Some((write, b.phase));
                        self.build = None;
                    }
                }
            }
        }

        let display = match self.fade {
            Some(f) => Display { cur: self.shown, next: f.set, blend: smooth01(f.progress) },
            None => Display { cur: self.shown, next: self.shown, blend: 0.0 },
        };
        (work, display)
    }

    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.build.is_none() && self.fade.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 100.0;

    /// Frames of a build at the normal pace / boosted
    fn build_frames(pace: u32) -> usize {
        STAGES.iter().map(|s| (COLUMNS / (s.columns * pace).min(COLUMNS)) as usize).sum()
    }

    /// Run frames until the scheduler idles (or `max` frames), checking the invariants
    fn run(s: &mut IrrScheduler, target: usize, max: usize) -> (usize, Vec<Option<Chunk>>, Vec<Display>) {
        let mut works = Vec::new();
        let mut shows = Vec::new();
        for f in 0..max {
            let (w, d) = s.next(target, DT);
            check(&w, &d);
            works.push(w);
            shows.push(d);
            if s.is_idle() && w.is_none() {
                return (f + 1, works, shows);
            }
        }
        (max, works, shows)
    }

    fn check(w: &Option<Chunk>, d: &Display) {
        assert!(d.cur < 3 && d.next < 3 && (0.0..=1.0).contains(&d.blend));
        if d.blend > 0.0 {
            assert_ne!(d.cur, d.next, "fading between two sets");
        }
        if let Some(c) = w {
            assert_ne!(c.write, d.cur, "writing the set on screen");
            assert_ne!(c.write, d.next, "writing the set fading in");
            assert_ne!(c.read, c.write);
            assert!(c.nx % 4 == 0 && c.nz % 4 == 0 && c.x0 + c.nx <= IRR_W && c.z0 + c.nz <= IRR_D);
            assert_eq!(d.cur, d.next, "no build while two sets are on screen");
        }
    }

    #[test]
    fn every_stage_covers_every_column_once() {
        for pace in [1, 4, BOOST, 4 * BOOST, COLUMNS] {
            let mut cover = vec![vec![0u32; COLUMNS as usize]; STAGES.len()];
            for (s, (x0, nx, z0, nz)) in build_chunks(pace) {
                for z in (z0 / 4)..(z0 + nz) / 4 {
                    for x in (x0 / 4)..(x0 + nx) / 4 {
                        cover[s][(z * COLS_X + x) as usize] += 1;
                    }
                }
            }
            assert!(cover.iter().all(|c| c.iter().all(|&n| n == 1)), "pace {pace}");
        }
        // the root-constant packing holds the largest chunk
        let c = Chunk { stage: STAGES[0], step: 0, read: 0, write: 1, x0: 124, nx: 128, z0: 124, nz: 128, phase: 0 };
        let k = c.consts();
        assert_eq!((k[3] & 0xFF, (k[3] >> 8) & 0xFF), (128, 128));
    }

    #[test]
    fn background_build_then_nothing_in_steady_play() {
        let mut s = IrrScheduler::new(1, 0, 1);
        let (frames, works, shows) = run(&mut s, 0, 100_000);
        assert_eq!(frames, build_frames(1) + 1, "one chunk per frame, then idle");
        assert!(shows.iter().all(|d| *d == Display { cur: 1, next: 1, blend: 0.0 }), "the shown volume never changes");
        // the build writes the two other sets alternately, stage by stage, for the next phase
        let ws: Vec<_> = works.iter().flatten().collect();
        assert!(ws.iter().all(|c| c.phase == 1 && c.write != 1 && c.read != 1));
        let first_write = ws[0].write;
        for c in &ws {
            assert_eq!(c.stage, STAGES[c.step]);
            assert_eq!(c.write == first_write, c.step.is_multiple_of(2));
        }
        // steady play: nothing at all, for as long as the time of day stays
        for _ in 0..10_000 {
            let (w, d) = s.next(0, DT);
            assert_eq!(w, None);
            assert_eq!(d, Display { cur: 1, next: 1, blend: 0.0 });
        }
    }

    #[test]
    fn ready_change_fades_in_step_with_the_sky_then_builds_the_one_after() {
        let mut s = IrrScheduler::new(0, 0, 1);
        run(&mut s, 0, 100_000);
        // the change: a fade over the sky's transition, eased like it, nothing built meanwhile
        let frames = (TIME_TRANSITION_DURATION / DT).round() as usize;
        let mut last = 0.0;
        let mut next_set = None;
        let mut f = 0;
        loop {
            let (w, d) = s.next(1, DT);
            check(&w, &d);
            if d.blend == 0.0 {
                // done: the faded-in set is the shown one, and the build of phase 2 starts
                assert_eq!(d.cur, next_set.unwrap());
                assert_eq!(w.expect("next build").phase, 2);
                break;
            }
            assert_eq!(w, None);
            assert_eq!(d.cur, 0);
            assert!(d.blend >= last);
            let sky = smooth01((f + 1) as f32 * DT / TIME_TRANSITION_DURATION);
            assert!((d.blend - sky).abs() < 1e-3, "frame {f}: fade {} vs sky {sky}", d.blend);
            last = d.blend;
            next_set = Some(d.next);
            f += 1;
        }
        assert!(f + 1 >= frames - 1 && f < frames + 1, "fade took {f} frames, the sky {frames}");
    }

    #[test]
    fn early_change_boosts_the_build_and_fades_late() {
        let mut s = IrrScheduler::new(2, 0, 1);
        // 10 frames into the background build the time of day changes
        for _ in 0..10 {
            s.next(0, DT);
        }
        let (frames, works, shows) = run(&mut s, 1, 100_000);
        // the old volume stays on screen until the build is done, then a short fade
        let first_fade = shows.iter().position(|d| d.blend > 0.0).unwrap();
        let boosted = works[..first_fade].iter().flatten().count();
        assert!(boosted < build_frames(1) / 4, "boosted: {boosted} frames");
        assert!(works[..first_fade].iter().flatten().all(|c| c.phase == 1));
        assert!(shows[..first_fade].iter().all(|d| d.cur == 2 && d.next == 2));
        assert!(works[first_fade..].iter().take_while(|w| w.is_none()).count() >= (LATE_FADE_S / DT) as usize - 2);
        let fade_frames = shows[first_fade..].iter().take_while(|d| d.blend > 0.0).count();
        assert!((fade_frames as f32 * DT - LATE_FADE_S).abs() < 0.03, "late fade {fade_frames} frames");
        assert!(frames > first_fade);
    }

    #[test]
    fn wrap_from_blue_hour_to_morning() {
        let mut s = IrrScheduler::new(0, 4, 1);
        let (_, works, _) = run(&mut s, 4, 100_000);
        assert!(works.iter().flatten().all(|c| c.phase == 0), "4 -> 0 is the next one");
        let mut shown_after = None;
        for _ in 0..1000 {
            let (w, d) = s.next(0, DT);
            check(&w, &d);
            if let (0.0, Some(w)) = (d.blend, w) {
                assert_eq!(w.phase, 1);
                shown_after = Some(d.cur);
                break;
            }
        }
        assert!(shown_after.is_some());
    }

    #[test]
    fn target_jumps_mid_fade_finish_quickly_then_rebuild() {
        let mut s = IrrScheduler::new(0, 0, 1);
        run(&mut s, 0, 100_000);
        for _ in 0..50 {
            s.next(1, DT); // half a second into the 3.2 s fade
        }
        // T again: the fade to 1 completes within LATE_FADE_S, then 2 is built (boosted)
        let (_, works, shows) = run(&mut s, 2, 100_000);
        let rest = shows.iter().take_while(|d| d.blend > 0.0).count();
        assert!(rest as f32 * DT <= LATE_FADE_S + 0.02, "{rest} frames");
        // then phase 2 (boosted), its late fade, and the build of phase 3 behind it
        let fade2 = rest + shows[rest..].iter().position(|d| d.blend > 0.0).unwrap();
        assert!(works[..fade2].iter().flatten().all(|c| c.phase == 2));
        assert!(works[fade2..].iter().flatten().all(|c| c.phase == 3));
        assert!(s.is_idle());
        let (_, d) = s.next(2, DT);
        assert_eq!(d.blend, 0.0);
    }

    #[test]
    fn two_phases_at_once_drop_the_stale_volume() {
        let mut s = IrrScheduler::new(0, 0, 1);
        run(&mut s, 0, 100_000); // phase 1 ready
        let (_, works, shows) = run(&mut s, 2, 100_000);
        let fade = shows.iter().position(|d| d.blend > 0.0).unwrap();
        assert!(works[..fade].iter().flatten().all(|c| c.phase == 2), "phase 1 skipped");
    }

    #[test]
    fn paused_fade_holds() {
        let mut s = IrrScheduler::new(0, 0, 1);
        run(&mut s, 0, 100_000);
        s.next(1, DT);
        let (_, d0) = s.next(1, 0.0);
        for _ in 0..100 {
            let (w, d) = s.next(1, 0.0);
            assert_eq!((w, d), (None, d0));
        }
    }

    /// A world switch mid-fade / mid-build: the new world's bake hands a fresh scheduler its
    /// shown set; it shows that set alone and starts the next phase's build from stage 0 in the
    /// two other sets (nothing of the old world's build carries over)
    #[test]
    fn world_switch_resets() {
        for (frames, target) in [(30usize, 0usize), (2000, 1), (2050, 1)] {
            let mut s = IrrScheduler::new(0, 0, 1);
            for f in 0..frames {
                s.next(if f < 1700 { 0 } else { target }, DT);
            }
            // (the world switch: bake_world_volumes -> IrrScheduler::new)
            let mut s = IrrScheduler::new(1, 0, 4);
            let (w, d) = s.next(0, DT);
            assert_eq!(d, Display { cur: 1, next: 1, blend: 0.0 });
            let w = w.expect("build of the next phase");
            assert_eq!((w.phase, w.step, w.x0, w.z0), (1, 0, 0, 0));
            assert!(w.write != 1 && w.read != 1);
        }
    }

    /// Random key presses / shard pickups / pauses: the invariants hold on every frame and the
    /// scheduler always comes to rest showing the target's volume
    #[test]
    fn fuzz_invariants() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..40 {
            let mut s = IrrScheduler::new((case % 3) as usize, (case % 5) as usize, 1 + case % 4);
            let mut target = (case % 5) as usize;
            for _ in 0..4000 {
                let r = rnd();
                if r % 97 == 0 {
                    target = (target + 1) % PHASES;
                } else if r % 389 == 0 {
                    target = (target + 2) % PHASES;
                }
                let dt = if r % 7 == 0 { 0.0 } else { DT };
                let (w, d) = s.next(target, dt);
                check(&w, &d);
            }
            let (_, _, shows) = run(&mut s, target, 100_000);
            assert!(s.is_idle(), "case {case}");
            let d = shows.last().unwrap();
            assert_eq!(s.shown_phase, target);
            assert_eq!(d.blend, 0.0);
        }
    }

    /// The whole build stays well under the per-frame budget's frame count at the normal pace
    /// (World 1: ~16 s at 100 FPS) and finishes in ~2 s boosted
    #[test]
    fn build_lengths() {
        assert_eq!(build_frames(1), 256 * 2 + 1024 + 32 * 2);
        assert!(build_frames(BOOST) <= 210);
    }
}
