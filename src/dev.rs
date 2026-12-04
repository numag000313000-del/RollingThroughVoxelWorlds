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

use std::time::Instant;

use windows::core::HSTRING;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;

use crate::acoustics::AcousticProbe;
use crate::camera::OrbitCamera;
use crate::d3d12::Renderer;
use crate::input::{self, FrameInput, VK_F7, VK_F8};
use crate::math::Vec3;
use crate::player::{Player, MAX_ENERGY, MAX_STORED_POWER};
use crate::sdf::TerrainType;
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
