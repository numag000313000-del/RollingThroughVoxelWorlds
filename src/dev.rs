//! Development tools (cfg(dev_tools): debug builds, or an optimised build with
//! `--features dev-tools`; never in the release exe): the debug keys and the diagnostic
//! window title.
//!  N   warp next to the next uncollected shard
//!  J   look at the next uncollected shard from ~20 m (outside its 12 m pickup range): its
//!      dynamic light on the ground
//!  L   dynamic point lights on / off (with F7: the same frame each way)
//!  G   the dreamy look (src/look.rs) on / off: off is the v1.1.0 image (with F7: the same
//!      frame each way); the light shafts go with it
//!  B   the light shafts (src/shaft.rs) on / off, the rest of the look kept (with F7: the
//!      same frame each way). The title shows "LS ON / OFF gate g": g the gate recorded this
//!      frame (0: the shaft passes skipped), and the shaft passes' GPU time as "LS"
//!  U   drop onto a cave floor below (World 1 Menger halls, World 3 roofed caves)
//!  H   the water on World 1's lowest floor (src/water.rs) on / off (with F7: the same frame
//!      each way). The title shows "WT ON / OFF gate g" and the water pass's GPU time as "WT"
//!  Y   drop onto World 1's lowest floor, into the water (an open spot near the ball)
//!  T   step the time of day (smooth transition; handled in main.rs with the release
//!      build's T, which works there once all the Shards are in)
//!  K   collect every Shard (unlocks the first person; main.rs)
//!  F7  freeze the simulation (camera, ball, time of day) for A/B screenshots
//!  F8  cycle the shader debug views (0 off, 1 AO, 2 voxel AO, 3 SDF AO, 4 shadow, 5 sun,
//!      6 GI, 7 hybrid-shadow path: black = voxel DDA hit, red = SDF hand-off inside, cyan =
//!      SDF soft, 8 baked sky visibility, 9 volumetric fog in-scatter x4, 10 fog layers:
//!      R open air, G enclosed air, B openness)

use std::collections::VecDeque;
use std::fmt::Write;
use std::time::Instant;

use windows::core::{Error, Result, HSTRING};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND};
use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;

use crate::acoustics::AcousticProbe;
use crate::camera::OrbitCamera;
use crate::d3d12::Renderer;
use crate::gpu_diag::GpuDiag;
use crate::input::{self, FrameInput, VK_F7, VK_F8};
use crate::math::Vec3;
use crate::player::{Player, MAX_ENERGY, MAX_STORED_POWER};
use crate::sdf::{Field, TerrainType};
use crate::world::WorldState;

/// Number of F8 debug views (0 = off)
const DEBUG_VIEWS: u32 = 11;

/// Put the ball (and the camera with it, its smoothing reset) at `target`
fn teleport(target: Vec3, player: &mut Player, camera: &mut OrbitCamera, probe: &mut AcousticProbe) {
    player.respawn(target);
    camera.reset(target);
    probe.reset();
}

/// J: a ball spot 14-30 m (horizontally) from the next uncollected shard from `from` on, outside
/// its pickup range and within 8 m of its height, and the camera yaw facing the shard
fn shard_view(ws: &WorldState, from: usize) -> Option<(usize, Vec3, f32)> {
    let n = ws.shards.len();
    let i = (0..n).map(|k| (from + k) % n).find(|&k| ws.shards[k].active)?;
    let base = ws.shards[i].base;
    let w = ws.preset();
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        let hint = base + Vec3::new(a.cos() * 20.0, 6.0, a.sin() * 20.0);
        let spot = crate::sdf::find_safe_spawn(hint, w.search_min_y, w.search_max_y, w.iterations, w.terrain);
        let d = spot - base;
        let h = (d.x * d.x + d.z * d.z).sqrt();
        if (14.0..=30.0).contains(&h) && d.y.abs() < 8.0 {
            return Some((i, spot, (-d.x).atan2(-d.z).to_degrees()));
        }
    }
    None
}

pub struct Dev {
    /// N: the search for the next uncollected shard starts here
    next_shard: usize,
    /// F8: shader debug view (0 off)
    pub view: u32,
    /// F7: simulation frozen
    pub paused: bool,
    /// L: no dynamic point lights uploaded
    pub lights_off: bool,
    /// G: the dreamy look off (the v1.1.0 image)
    pub look_off: bool,
    /// B: the light shafts off
    pub shafts_off: bool,
    /// H: the water off
    pub water_off: bool,
    /// Total floating-origin shift since the world was loaded (title: absolute position)
    origin_offset: Vec3,
    origin_shifts: u32,
    /// Start-up: unpacking the shaders (ms)
    unpack_ms: f32,
    // the title's statistics window (0.5 s)
    stat_time: Instant,
    stat_frames: u32,
    /// Worst frame time and irradiance build segment of the window (the per-pass times shown
    /// are a single frame's)
    frame_peak: f32,
    irr_peak: f32,
    /// The shallow-water steps' GPU time and step count summed over the window's timed frames
    /// (a step runs at 60 Hz, not every frame: the title shows the mean per frame)
    ws_ms: f32,
    ws_steps: usize,
    ws_frames: u32,
}

impl Dev {
    pub fn new(unpack_ms: f32) -> Self {
        Dev {
            next_shard: 0,
            view: 0,
            paused: false,
            lights_off: false,
            look_off: false,
            shafts_off: false,
            water_off: false,
            origin_offset: Vec3::ZERO,
            origin_shifts: 0,
            unpack_ms,
            stat_time: Instant::now(),
            stat_frames: 0,
            frame_peak: 0.0,
            irr_peak: 0.0,
            ws_ms: 0.0,
            ws_steps: 0,
            ws_frames: 0,
        }
    }

    /// A world was loaded: positions count from its origin again
    pub fn world_loaded(&mut self) {
        self.origin_offset = Vec3::ZERO;
    }

    /// The floating origin moved everything by `delta`
    pub fn origin_shifted(&mut self, delta: Vec3) {
        self.origin_offset = self.origin_offset + delta;
        self.origin_shifts += 1;
    }

    /// The debug keys of this frame. Returns true when the ball was teleported (the caller
    /// resets the temporal history).
    pub fn keys(&mut self, input: &FrameInput, ws: &mut WorldState, player: &mut Player, camera: &mut OrbitCamera, probe: &mut AcousticProbe) -> bool {
        let mut moved = false;
        if input.pressed(b'N' as usize) {
            let n = ws.shards.len();
            if let Some(i) = (0..n).map(|k| (self.next_shard + k) % n).find(|&k| ws.shards[k].active) {
                self.next_shard = i + 1;
                let target = ws.shards[i].base + Vec3::new(0.0, 1.35, 0.0) - camera.flat_forward() * 4.0;
                teleport(target, player, camera, probe);
                moved = true;
            }
        }
        if input.pressed(b'J' as usize) {
            if let Some((i, target, yaw)) = shard_view(ws, self.next_shard) {
                self.next_shard = i + 1;
                teleport(target, player, camera, probe);
                camera.yaw_deg = yaw;
                moved = true;
            }
        }
        if input.pressed(b'U' as usize) {
            let roofed = ws.preset().terrain == TerrainType::GyroidCavern;
            if let Some(target) = ws.field.find_cave_spot(player.body.pos, roofed) {
                teleport(target, player, camera, probe);
                moved = true;
            }
        }
        if input.pressed(b'Y' as usize) && ws.preset().terrain == TerrainType::MengerCathedral {
            if let Some(target) = ws.field.find_flooded_spot(player.body.pos) {
                teleport(target, player, camera, probe);
                moved = true;
            }
        }
        if input.pressed(b'L' as usize) {
            self.lights_off = !self.lights_off;
        }
        if input.pressed(b'G' as usize) {
            self.look_off = !self.look_off;
        }
        if input.pressed(b'B' as usize) {
            self.shafts_off = !self.shafts_off;
        }
        if input.pressed(b'H' as usize) {
            self.water_off = !self.water_off;
        }
        if input.pressed(VK_F7) {
            self.paused = !self.paused;
        }
        if input.pressed(VK_F8) {
            self.view = (self.view + 1) % DEBUG_VIEWS;
        }
        moved
    }

    /// Per frame (after it was submitted): statistics, and every 0.5 s the diagnostic title
    #[allow(clippy::too_many_arguments)]
    pub fn frame_done(
        &mut self,
        hwnd: HWND,
        dt: f32,
        renderer: &Renderer,
        ws: &WorldState,
        player: &Player,
        camera: &OrbitCamera,
        probe: &AcousticProbe,
        audio_ok: bool,
        dyn_count: u32,
        shaft_gate: f32,
        water_gate: f32,
    ) {
        let d = &renderer.diag;
        self.stat_frames += 1;
        self.frame_peak = self.frame_peak.max(dt);
        if let Some(l) = d.layout {
            self.irr_peak = self.irr_peak.max(d.pass_ms[0]);
            self.ws_ms += d.pass_ms[6..6 + l.sim].iter().sum::<f32>();
            self.ws_steps += l.sim;
            self.ws_frames += 1;
        }
        let elapsed = self.stat_time.elapsed().as_secs_f32();
        if elapsed < 0.5 {
            return;
        }
        let fps = self.stat_frames as f32 / elapsed;
        let abs = player.body.pos - self.origin_offset;
        // GPU time per pass: irradiance update, raymarch, shadow temporal, shadow filter (2),
        // resolve, shallow-water steps and water (only with its gate open), auto exposure, bloom
        // (7), light shafts (mask + blur x3, only with their gate open), tone map, CAS, copy /
        // present (AE listed last: the order the tools parse; WT / WS / LS 0 while skipped). One
        // frame's, but WS the window's mean per frame
        let pm = &d.pass_ms[..d.pass_count];
        let ws_mean = if self.ws_frames > 0 { self.ws_ms / self.ws_frames as f32 } else { 0.0 };
        let ws_steps = if self.ws_frames > 0 { self.ws_steps as f32 / self.ws_frames as f32 } else { 0.0 };
        let passes = if let Some(l) = d.layout {
            let o = 6 + l.sim; // after the shallow-water steps
            let w = l.water;
            let tm = pm.len() - 3;
            format!(
                " (IRR {:.2} RM {:.2} TP {:.2} AT {:.2} RS {:.2} BL {:.2} LS {:.3} WT {:.3} WS {:.3} TM {:.2} CAS {:.2} CP {:.2} AE {:.2})",
                pm[0],
                pm[1],
                pm[2],
                pm[3] + pm[4],
                pm[5],
                pm[o + w + 1..o + w + 8].iter().sum::<f32>(),
                pm[o + w + 8..o + w + 8 + l.shafts].iter().sum::<f32>(),
                if w > 0 { pm[o] } else { 0.0 },
                ws_mean,
                pm[tm],
                pm[tm + 1],
                pm[tm + 2],
                pm[o + w]
            )
        } else {
            String::new()
        };
        let title = format!(
            "Rolling Through Voxel Worlds [dev] | {:.1} FPS | GPU {:.2} ms{} | peak IRR {:.2} frame {:.1} ms | AE {:+.2} EV (target {:+.2}) scene {:.2} ({:.2}) | {}x{} -> {}x{} | {} | {} | [{}] {} | Speed {:.1} (Max {:.1}) | Energy {:.0}/{:.0} Charge {:.0}/{:.0} | FOV {:.0} | Enc {:.2} Room {:.2} | bake {:.1}+{:.1}+{:.1} ms unpack {:.2} ms | abs {:.0},{:.0} y {:.0} shifts {}{}{}{} | DL {}{}{} | LS {} gate {:.2} | WT {} gate {:.2} WS {:.2} steps/frame",
            fps,
            d.gpu_ms,
            passes,
            self.irr_peak,
            self.frame_peak * 1000.0,
            d.exposure_state[0],
            d.exposure_state[1],
            d.exposure_state[3],
            d.exposure_state[2],
            renderer.internal_w,
            renderer.internal_h,
            renderer.out_w,
            renderer.out_h,
            ws.preset().title,
            ws.phase_name(),
            if player.effectively_grounded { "GND" } else { "AIR" },
            player.status,
            player.speed(),
            player.current_max_speed,
            player.energy,
            MAX_ENERGY,
            player.stored_power,
            MAX_STORED_POWER,
            camera.fov_deg,
            probe.enclosure,
            probe.room_size,
            d.bake_ms[0],
            d.bake_ms[1],
            d.bake_irr_ms,
            self.unpack_ms,
            abs.x,
            abs.z,
            player.body.pos.y,
            self.origin_shifts,
            if self.paused { " | PAUSED" } else { "" },
            if input::is_locked() { "" } else { " | click to lock" },
            if audio_ok { "" } else { " | NO AUDIO DEVICE" },
            dyn_count,
            if self.lights_off { " off" } else { "" },
            if self.look_off { " | LOOK off" } else { "" },
            if self.shafts_off || self.look_off { "OFF" } else { "ON" },
            shaft_gate,
            if self.water_off || self.look_off { "OFF" } else { "ON" },
            water_gate,
            ws_steps,
        );
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
        }
        self.stat_frames = 0;
        self.frame_peak = 0.0;
        self.irr_peak = 0.0;
        self.ws_ms = 0.0;
        self.ws_steps = 0;
        self.ws_frames = 0;
        self.stat_time = Instant::now();
    }
}

// ---------------------------------------------------------------------------------------------
// Benchmark runs (all optional, after the usual "WxH" / "novsync"):
//  --bench-scene=<name>          a fixed scene (SCENES): borderless fullscreen (the monitor's
//                                size), the ball pinned, the camera fixed, no input, the clock
//                                at BENCH_DT a frame
//  --bench-frames=<N>            measured frames (default 210), then the exe exits
//  --bench-log=<csv>             one row per measured frame: the time-of-day state and the GPU
//                                time of every pass (gpu_diag.rs's timestamps)
//  --bench-capture=<wpix>        a PIX GPU capture of measured frame --bench-capture-frame=<N>
//                                (only when PIX launched the exe: WinPixGpuCapturer.dll loaded)
//  --bench-irr-blend=off         A/B: the irradiance cross-fade weight held at 0 (the next
//                                volume's lookup skipped; the fade itself is not shown)
//  --bench-t=<f1,f2,..>          the measured frames at which T fires, instead of the scene's
// ---------------------------------------------------------------------------------------------

/// Simulation step of a benchmark run: every frame advances the clock by exactly this (the sky,
/// the irradiance fade, the water and the exposure the same frame for frame on any GPU)
const BENCH_DT: f32 = 1.0 / 60.0;
/// Frames run before the measured ones (none logged): at least this many (the exposure, the
/// light-shaft gate and the water settle) and until the irradiance scheduler idles (the next
/// time of day's volume built in the background), but no more than BENCH_PREROLL_MAX
const BENCH_PREROLL_MIN: u32 = 300;
const BENCH_PREROLL_MAX: u32 = 6000;
const BENCH_FRAMES_DEFAULT: u32 = 210;
/// The orbit camera's FOV at rest
const BENCH_FOV: f32 = 60.0;

/// Where a scene's ball goes (dropped onto the ground below it)
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    /// The world's spawn
    Spawn,
    /// World 1's lowest floor, in the water (Y's spot near the spawn)
    Flooded,
    /// A cave floor under rock (U's spot in World 3 near the spawn)
    RoofedCave,
}

/// A fixed benchmark scene. The camera looks `pitch` degrees down toward `yaw` (0: +Z; None:
/// the most open of 16 directions) from `dist` m behind and `lift` m above the ball's pivot.
#[derive(Clone, Copy, Debug)]
struct Scene {
    name: &'static str,
    world: usize,
    spot: Spot,
    yaw: Option<f32>,
    pitch: f32,
    dist: f32,
    lift: f32,
    /// Measured frames at which the time of day steps on (as T does)
    t_frames: &'static [u32],
}

/// World 2 from 40 m over the spawn, looking 12 degrees down into the distance
const W2_HIGH: Scene = Scene { name: "w2_steady", world: 1, spot: Spot::Spawn, yaw: None, pitch: 12.0, dist: 0.0, lift: 40.0, t_frames: &[] };

const SCENES: [Scene; 6] = [
    // the start view of World 1 (the orbit camera's yaw, pitch and radius)
    Scene { name: "w1_default", world: 0, spot: Spot::Spawn, yaw: Some(0.0), pitch: 17.5, dist: 5.0, lift: 0.0, t_frames: &[] },
    // the water across World 1's lowest floor
    Scene { name: "w1_water", world: 0, spot: Spot::Flooded, yaw: None, pitch: 20.0, dist: 6.0, lift: 0.0, t_frames: &[] },
    W2_HIGH,
    // the same camera; T at measured frame 30 (the ready volume cross-fades in, 3.2 s)
    Scene { name: "w2_tod_mid", t_frames: &[30], ..W2_HIGH },
    // the same camera; T at frames 30, 45, 60 (the fade cut short, then a boosted build)
    Scene { name: "w2_tod_burst", t_frames: &[30, 45, 60], ..W2_HIGH },
    // a World 3 cave, looking toward its most open side from the ball's pivot (the ball hidden:
    // behind it the rock leaves the orbit camera under a metre, the ball would fill the view)
    Scene { name: "w3_cavern", world: 2, spot: Spot::RoofedCave, yaw: None, pitch: 5.0, dist: 0.0, lift: 0.0, t_frames: &[] },
];

/// Unit view direction for `yaw` (deg, 0: +Z) and `pitch` degrees down
fn view_dir(yaw: f32, pitch: f32) -> Vec3 {
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sy, cy) = yaw.to_radians().sin_cos();
    Vec3::new(cp * sy, -sp, cp * cy)
}

/// The yaw (deg) of the most open of 16 level directions from `from`: the longest free ray (up
/// to 400 m; the first on a tie)
fn open_yaw(field: &Field, from: Vec3) -> f32 {
    let mut best = (0.0f32, -1.0f32);
    for k in 0..16 {
        let yaw = k as f32 * 22.5;
        let d = field.raycast_voxel(from, view_dir(yaw, 0.0), 400.0).map_or(400.0, |(d, _)| d);
        if d > best.1 {
            best = (yaw, d);
        }
    }
    best.0
}

/// PIX's programmatic capture of the next `frames` frames into `path` (a NUL-terminated wide
/// string): what pix3_win.h's PIXGpuCaptureNextFrames calls, the capturer's CaptureNextFrame
/// export. Only when the exe was launched by PIX: WinPixGpuCapturer.dll is already loaded
/// (nothing is loaded here; no DLL of the exe's own). Returns how the request went.
fn pix_capture_next_frames(path: &[u16], frames: u32) -> &'static str {
    use windows::core::{s, w, HRESULT, PCWSTR};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe {
        let Ok(module) = GetModuleHandleW(w!("WinPixGpuCapturer.dll")) else {
            return "no-capturer";
        };
        let Some(f) = GetProcAddress(module, s!("CaptureNextFrame")) else {
            return "no-export";
        };
        let f: unsafe extern "system" fn(PCWSTR, u32) -> HRESULT = std::mem::transmute(f);
        if f(PCWSTR(path.as_ptr()), frames).is_ok() { "requested" } else { "refused" }
    }
}

/// Columns of a --bench-log row after its state: the GPU time of each pass (ms) - WS the sum of
/// the frame's shallow-water steps, LSx 0 / WT 0 while their gates are shut
const PASS_NAMES: [&str; 23] = [
    "IRR", "RM", "TP", "AT1", "AT2", "RS", "WS", "WT", "AE", "BD1", "BD2", "BD3", "BD4", "BU3", "BU2", "BU1", "LSM", "LSB1", "LSB2",
    "LSB3", "TM", "CAS", "CP",
];

/// The collected frame's GPU time (ms), shallow-water steps and pass times in PASS_NAMES order
/// (None: a frame of another shape)
fn pass_columns(d: &GpuDiag) -> Option<(f32, usize, [f32; 23])> {
    let l = d.layout?;
    let pm = &d.pass_ms[..d.pass_count];
    let mut c = [0.0f32; 23];
    c[..6].copy_from_slice(&pm[..6]);
    let o = 6 + l.sim; // after the shallow-water steps
    let w = l.water;
    c[6] = pm[6..o].iter().fold(0.0, |a, b| a + b);
    if w > 0 {
        c[7] = pm[o];
    }
    c[8] = pm[o + w];
    c[9..16].copy_from_slice(&pm[o + w + 1..o + w + 8]);
    c[16..16 + l.shafts].copy_from_slice(&pm[o + w + 8..o + w + 8 + l.shafts]);
    let tm = pm.len() - 3;
    c[20..23].copy_from_slice(&pm[tm..]);
    Some((d.gpu_ms, l.sim, c))
}

/// One frame's state for its --bench-log row (taken as it is recorded; the row is written once
/// its GPU timestamps are back, two frames later)
#[derive(Clone, Copy, Debug)]
pub struct BenchFrame {
    /// The time of day the sky is at or heading to
    pub phase: usize,
    /// WorldState::tod_progress
    pub tod: f32,
    /// The irradiance cross-fade (0: one volume read)
    pub irr_blend: f32,
    /// The irradiance build chunk recorded (None: no build dispatch)
    pub irr_chunk: Option<crate::irradiance::Chunk>,
    pub shaft_gate: f32,
    pub water_gate: f32,
    /// The sun direction recorded
    pub sun: [f32; 3],
    /// Wall-clock time since the previous frame (s)
    pub wall_dt: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BenchStage {
    /// Frames run so far before the measured ones
    Preroll(u32),
    /// The measured frame being run
    Measure(u32),
    /// Every measured frame run: waiting for the last timestamps (frames run so far)
    Drain(u32),
}

pub struct Bench {
    scene: Scene,
    frames: u32,
    log_path: Option<String>,
    /// --bench-capture: the file (NUL-terminated wide) and the measured frame
    capture: Option<(Vec<u16>, u32)>,
    capture_result: &'static str,
    /// --bench-irr-blend=off
    irr_blend_off: bool,
    /// Measured frames at which T fires (the scene's, or --bench-t)
    t_frames: Vec<u32>,
    ball: Vec3,
    yaw: f32,
    cam_pos: Vec3,
    cam_fwd: Vec3,
    stage: BenchStage,
    /// Frames run (the clock)
    iterations: u32,
    preroll_frames: u32,
    /// Rows waiting for their timestamps: GPU-diag frame number, measured frame, its state
    pending: VecDeque<(u64, u32, BenchFrame)>,
    rows: String,
    written: u32,
    timed: u32,
    sizes: (u32, u32, u32, u32),
}

fn arg_error(msg: String) -> Error {
    Error::new(E_INVALIDARG, msg)
}

impl Bench {
    /// The --bench-* options of the command line (None: no --bench-scene, a normal run)
    pub fn from_args() -> Result<Option<Bench>> {
        let mut scene = None;
        let mut frames = BENCH_FRAMES_DEFAULT;
        let mut log_path = None;
        let mut capture_path = None;
        let mut capture_frame = None;
        let mut irr_blend_off = false;
        let mut t_frames = None;
        for a in std::env::args().skip(1) {
            if let Some(v) = a.strip_prefix("--bench-scene=") {
                let names: Vec<&str> = SCENES.iter().map(|s| s.name).collect();
                let found = SCENES.iter().find(|s| s.name == v).copied();
                scene = Some(found.ok_or_else(|| arg_error(format!("unknown --bench-scene={v} (one of {})", names.join(", "))))?);
            } else if let Some(v) = a.strip_prefix("--bench-frames=") {
                frames = v.parse().ok().filter(|&n| n > 0).ok_or_else(|| arg_error(format!("bad --bench-frames={v}")))?;
            } else if let Some(v) = a.strip_prefix("--bench-log=") {
                log_path = Some(v.to_string());
            } else if let Some(v) = a.strip_prefix("--bench-capture=") {
                capture_path = Some(v.encode_utf16().chain([0]).collect::<Vec<u16>>());
            } else if let Some(v) = a.strip_prefix("--bench-t=") {
                let list: Option<Vec<u32>> = v.split(',').filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect();
                t_frames = Some(list.ok_or_else(|| arg_error(format!("bad --bench-t={v}")))?);
            } else if a == "--bench-irr-blend=off" {
                irr_blend_off = true;
            } else if let Some(v) = a.strip_prefix("--bench-capture-frame=") {
                capture_frame = Some(v.parse::<u32>().map_err(|_| arg_error(format!("bad --bench-capture-frame={v}")))?);
            }
        }
        let Some(scene) = scene else {
            return Ok(None);
        };
        let capture = match (capture_path, capture_frame) {
            (Some(p), f) => Some((p, f.unwrap_or(frames / 2).min(frames - 1))),
            (None, _) => None,
        };
        Ok(Some(Bench {
            scene,
            frames,
            log_path,
            capture,
            capture_result: "none",
            irr_blend_off,
            t_frames: t_frames.unwrap_or_else(|| scene.t_frames.to_vec()),
            ball: Vec3::ZERO,
            yaw: 0.0,
            cam_pos: Vec3::ZERO,
            cam_fwd: Vec3::new(0.0, 0.0, 1.0),
            stage: BenchStage::Preroll(0),
            iterations: 0,
            preroll_frames: 0,
            pending: VecDeque::new(),
            rows: String::new(),
            written: 0,
            timed: 0,
            sizes: (0, 0, 0, 0),
        }))
    }

    /// The scene's world
    pub fn world(&self) -> usize {
        self.scene.world
    }

    /// The scene's world is loaded: the ball onto its spot (it stays there: no physics steps
    /// run), the camera fixed
    pub fn setup(&mut self, ws: &WorldState, player: &mut Player, camera: &mut OrbitCamera, probe: &mut AcousticProbe) {
        let field = &ws.field;
        let spot = match self.scene.spot {
            Spot::Spawn => Some(ws.spawn),
            Spot::Flooded => field.find_flooded_spot(ws.spawn),
            Spot::RoofedCave => field.find_cave_spot(ws.spawn, true),
        }
        .unwrap_or(ws.spawn);
        // resting on the ground below the spot
        let r = player.body.radius;
        let ball = match field.raycast_voxel(spot, Vec3::new(0.0, -1.0, 0.0), 4.0) {
            Some((d, _)) => spot - Vec3::new(0.0, d - r, 0.0),
            None => spot,
        };
        teleport(ball, player, camera, probe);
        let pivot = ball + Vec3::new(0.0, crate::camera::PIVOT_HEIGHT + self.scene.lift, 0.0);
        let yaw = self.scene.yaw.unwrap_or_else(|| open_yaw(field, pivot));
        let fwd = view_dir(yaw, self.scene.pitch);
        // in front of the geometry behind it (as the spring arm keeps it)
        let dist = self.scene.dist;
        let back = field.raycast_voxel(pivot, -fwd, dist + 0.5).map_or(dist, |(d, _)| (d - 0.4).clamp(0.0, dist));
        self.ball = ball;
        self.yaw = yaw;
        self.cam_pos = pivot - fwd * back;
        self.cam_fwd = fwd;
    }

    /// This frame's simulation step and clock (s)
    pub fn clock(&mut self) -> (f32, f32) {
        let t = self.iterations as f32 * BENCH_DT;
        self.iterations += 1;
        (BENCH_DT, t)
    }

    fn measured(&self) -> Option<u32> {
        match self.stage {
            BenchStage::Measure(m) => Some(m),
            _ => None,
        }
    }

    /// Whether the time of day steps on this frame
    pub fn time_step_due(&self) -> bool {
        self.measured().is_some_and(|m| self.t_frames.contains(&m))
    }

    /// --bench-irr-blend=off: the cross-fade weight to record (`blend` the scheduler's)
    pub fn irr_blend(&self, blend: f32) -> f32 {
        if self.irr_blend_off { 0.0 } else { blend }
    }

    /// The fixed camera (after the orbit camera's own update)
    pub fn place_camera(&self, camera: &mut OrbitCamera) {
        camera.pos = self.cam_pos;
        camera.forward = self.cam_fwd;
        camera.roll_deg = 0.0;
        camera.fov_deg = BENCH_FOV;
        camera.yaw_deg = self.yaw;
        camera.pitch_deg = self.scene.pitch;
    }

    /// Before the frame is recorded: the PIX capture of the measured frame asked for
    pub fn before_frame(&mut self) {
        if let (Some(m), Some((path, frame))) = (self.measured(), &self.capture) {
            if m == *frame {
                self.capture_result = pix_capture_next_frames(path, 1);
            }
        }
    }

    fn write_row(&mut self, m: u32, st: &BenchFrame, timings: Option<(f32, usize, [f32; 23])>) {
        let (stage, cols) = st.irr_chunk.map_or((-1, 0), |c| (c.step as i32, c.nx * c.nz / 16));
        let captured = self.capture.as_ref().is_some_and(|(_, f)| *f == m);
        let _ = write!(
            self.rows,
            "{m},{:.4},{},{:.4},{:.4},{stage},{cols},{:.4},{:.4},{:.4},{:.4},{:.4},{:.3},{}",
            m as f32 * BENCH_DT,
            st.phase,
            st.tod,
            st.irr_blend,
            st.shaft_gate,
            st.water_gate,
            st.sun[0],
            st.sun[1],
            st.sun[2],
            st.wall_dt * 1000.0,
            u8::from(captured)
        );
        match timings {
            Some((gpu, steps, c)) => {
                let _ = write!(self.rows, ",{gpu:.4},{steps}");
                for v in c {
                    let _ = write!(self.rows, ",{v:.4}");
                }
                self.timed += 1;
            }
            None => self.rows.push_str(&",".repeat(2 + PASS_NAMES.len())),
        }
        self.rows.push('\n');
        self.written += 1;
    }

    /// After the frame was submitted: queue its row, write the rows whose timestamps are back,
    /// step the run on. Returns true when it is over (every measured frame written, the log
    /// saved): the caller exits.
    pub fn frame_done(&mut self, renderer: &Renderer, state: BenchFrame) -> Result<bool> {
        let d = &renderer.diag;
        self.sizes = (renderer.internal_w, renderer.internal_h, renderer.out_w, renderer.out_h);
        if let Some(m) = self.measured() {
            // (the frame just recorded)
            self.pending.push_back((d.frames_started() - 1, m, state));
        }
        if let Some(n) = d.collected_frame {
            let timings = pass_columns(d);
            while let Some(&(f, m, st)) = self.pending.front() {
                if f > n {
                    break;
                }
                self.pending.pop_front();
                // (an older one passed over has no timings)
                self.write_row(m, &st, if f == n { timings } else { None });
            }
        }
        self.stage = match self.stage {
            BenchStage::Preroll(n) => {
                let idle = state.irr_chunk.is_none() && state.irr_blend == 0.0;
                if (n + 1 >= BENCH_PREROLL_MIN && idle) || n + 1 >= BENCH_PREROLL_MAX {
                    self.preroll_frames = n + 1;
                    BenchStage::Measure(0)
                } else {
                    BenchStage::Preroll(n + 1)
                }
            }
            BenchStage::Measure(m) if m + 1 < self.frames => BenchStage::Measure(m + 1),
            BenchStage::Measure(_) => BenchStage::Drain(0),
            BenchStage::Drain(n) => BenchStage::Drain(n + 1),
        };
        if let BenchStage::Drain(n) = self.stage {
            // (a few frames: the last timestamps come back two frames later)
            if self.written >= self.frames || n >= 8 {
                while let Some((_, m, st)) = self.pending.pop_front() {
                    self.write_row(m, &st, None);
                }
                self.save()?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn save(&self) -> Result<()> {
        let Some(path) = &self.log_path else {
            return Ok(());
        };
        let (iw, ih, ow, oh) = self.sizes;
        let mut text = format!(
            "# scene={} world={} ball={:.2},{:.2},{:.2} cam={:.2},{:.2},{:.2} yaw={:.1} pitch={:.1} fov={BENCH_FOV} dt=1/60 preroll={} frames={} timed={} internal={iw}x{ih} out={ow}x{oh} pix_capture={} irr_blend={} t={:?}\n",
            self.scene.name,
            self.scene.world + 1,
            self.ball.x,
            self.ball.y,
            self.ball.z,
            self.cam_pos.x,
            self.cam_pos.y,
            self.cam_pos.z,
            self.yaw,
            self.scene.pitch,
            self.preroll_frames,
            self.written,
            self.timed,
            self.capture_result,
            if self.irr_blend_off { "off" } else { "on" },
            self.t_frames,
        );
        text.push_str("frame,sim_s,phase,tod,irr_blend,irr_stage,irr_cols,shaft_gate,water_gate,sun_x,sun_y,sun_z,wall_ms,pix_capture,gpu_ms,ws_steps");
        for n in PASS_NAMES {
            text.push(',');
            text.push_str(n);
        }
        text.push('\n');
        text.push_str(&self.rows);
        let io = |e: std::io::Error| Error::new(E_FAIL, format!("--bench-log {path}: {e}"));
        if let Some(dir) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        std::fs::write(path, text).map_err(io)
    }
}

/// No keys, no mouse: a benchmark run's input
pub fn no_input() -> FrameInput {
    FrameInput { keys: [false; 256], pressed: [false; 256], released: [false; 256], mouse_dx: 0, mouse_dy: 0, look_active: false }
}
